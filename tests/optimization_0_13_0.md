# 0.13.0 성능 최적화 측정

## 비교 기준 (2026-12-01)

Mac mini `Macmini9,1`, Apple M1 (4P+4E), RAM 8 GB, macOS 27.2 (26B123)에서 측정했다. elk-rs `31994f0c`는 Rust 1.97.1의 release + `mimalloc-alloc`, elk-lean `56a01f0a`는 Lean 4.35.0의 ThinLTO + PGO release를 사용했다. JS는 Node 24.22.1, 기준 레이아웃은 Temurin 21에서 실행한 Java ELK 0.12.2다.

두 CLI에 같은 JSON을 전달해 파싱부터 직렬화까지 측정했다. 합성 입력은 3회 워밍업 후 10회, 실제 입력은 1회 워밍업 후 3회 실행했다. 세 라운드에서 엔진 실행 순서를 번갈아 바꾸고, 입력별 라운드 평균의 중앙값을 구했다. 표의 총합은 이 중앙값을 더한 값이다.

| 초기 비교 | 입력 | Rust | Lean | Rust가 빠른 입력 |
|---|---:|---:|---:|---:|
| 합성, 양쪽 모두 Java와 일치, native 평균 | 14 | 8.001 ms | 12.575 ms | 13 |
| 같은 입력, NAPI 평균 | 14 | 8.195 ms | 12.655 ms | 13 |
| 같은 입력, Node CJS WASM 평균 | 14 | 10.930 ms | 19.582 ms | 13 |
| 실제 모델, Lean 1스레드, native 총합 | 1,447 | 2,358.38 ms | 2,903.48 ms | 1,373 |
| 같은 모델, Lean 최대 8스레드, native 총합 | 1,447 | 2,289.75 ms | 2,328.60 ms | 1,209 |

실제 모델은 양쪽이 제공하는 공통 코퍼스에서 동일한 예외를 내는 ticket 588을 제외했다. 두 NAPI의 1,447개 출력을 키 집합, 배열 순서 및 수치 절대오차 `1e-6`로 비교했다. 합성 전체 26개 중 초기 버전에서 12개는 양쪽 모두 Java와 일치한다는 조건을 충족하지 못했다. 기본 Force, Stress, MRTree, Radial을 크기별로 별도 검증한다. Radial은 입력 파일 처리 순서를 바꾼 독립 JVM에서도 결과가 달랐다.

합성 전체 및 Java 일치 입력을 구분한 평균과 실제 코퍼스 합계는 [초기 비교 CSV](optimization_0_13_0/baseline.csv)에 기록했다. `rust_lower_ms_count`는 해당 조건에서 Rust의 중앙값이 더 낮은 입력 수다.

## 우선순위와 측정 지점

| 순서 | 대상 | 초기 관찰 | 재측정할 입력 |
|---:|---|---|---|
| 1 | 독립 계층의 병렬 레이아웃 | Lean 최대 8스레드에서 Trilateration 39.53 대 17.63 ms, PrintingPress-Validation 30.04 대 13.38 ms (Rust 대 Lean). 소요 시간 차이가 가장 큰 실제 입력이다. | Ptolemy 계층 JSON과 ELKT, 계층을 평탄화한 대조군 |
| 2 | RectPacking 경계 탐색 | `rectpacking_xlarge`에서 두 경계 스캔이 Rust 표본의 32.7%. Native 3.127 대 2.860 ms, WASM 6.214 대 4.847 ms. | RectPacking 세 크기, native와 WASM |
| 3 | 작은 그래프 호출당 비용 | ticket 405 표본에서 꺼진 trace의 문자열 구성에 약 10%, trace 경로 환경 조회에 약 3.4%. 옵션 메타데이터 복제도 모델마다 반복된다. | ticket 405, `layered_small`, 공개 JSON API |
| 4 | Layered P3·P5 | `layered_xlarge` 89.08 대 146.80 ms. Rust 표본의 42.8%가 교차 최소화, 21.5%가 라우팅에 걸렸다. | `layered_xlarge`, crossing minimization 두 모드, 라우팅 세 종류 |

## 재현

`elk bench --threads 1 --iterations 1 --warmup 0 --dump-dir "$OUT/inputs" --output "$OUT/inputs.csv"`로 합성 JSON을 생성한다. 해당 CSV의 `scenario`를 TSV의 `model_rel_path`로 쓰고, `<scenario>.json`의 절대경로를 `input_json`으로 지정한다. 실제 모델은 `elk-lean/tests/tmp/model_parity/inputs.tsv`의 ELKT 898개와 JSON 550개에서 예상 예외인 ticket 588을 제외한 1,447개다. 두 엔진에 같은 TSV를 전달한다. 작업 디렉터리 기준 상대 경로를 사용하는 manifest는 두 도구에서 같은 파일을 가리키도록 준비한다. 각 라운드의 원본 CSV에서는 양쪽 시나리오 이름 집합과 행 수를 먼저 확인한다.

```sh
cargo build --release -p org-eclipse-elk-graph-json --bin perf_benchmark --features mimalloc-alloc
target/release/perf_benchmark --engine rust_api --mode models --manifest "$MANIFEST" \
  --iterations 10 --warmup 3 --limit 2000 --output "$OUT/rust.csv"
../elk-lean/.lake/build/release/bin/elk bench --threads 1 --mode models --manifest "$MANIFEST" \
  --iterations 10 --warmup 3 --limit 2000 --output "$OUT/lean.csv"
```

실제 코퍼스에서는 `--iterations 3 --warmup 1`로 바꾸고 Lean `--threads 8` 조합도 별도로 실행한다. NAPI·WASM 측정은 각 배포 백엔드를 명시적으로 선택한 뒤 같은 객체를 `ELK.layout(graph)`으로 실행한다. 패키지 선택과 Java 기준 생성, 결과 비교는 타이머 밖에서 수행한다.

## 알고리즘 기본값과 합성 입력 검증

- Force와 MRTree에서 같은 속성 ID에 대한 알고리즘별 기본값을 복원했다. Stress는 인라인 간선 레이블 기본값을 복원하고, 미지정 간격과 패딩을 입력에 직접 쓰던 경로를 제거했다. Top-down에서 코어가 먼저 읽은 패딩은 Java처럼 이후 레이아웃에도 적용된다.
- MRTree는 자식 순서를 정한 뒤 레벨 계산기를 실행한다. 레벨 정보가 복원되면서 포크의 간선 굴곡점과 끝점이 Java와 일치했다.
- Radial은 Eades의 각도 연산 순서, Java의 엄격한 모서리 겹침 판정, 반지름 확장 벡터의 연산 순서를 따른다. 노드 크기 기준은 자식의 가중치 합과 노드 대각선 중 큰 값을 캐시하고, 잎 개수 기준은 서브트리의 잎 개수를 사용한다. JSON에서 지정한 `wedgeCriteria`와 `sorter`를 해당 열거형으로 해석한다.
- 보정 후 기본 합성 입력의 전체 JSON이 Rust와 Lean에서 26/26 일치했다. 한 번의 원본 Java 실행과는 24/26이 일치했다. Radial 3개는 독립 JVM의 순회 순서에 영향을 받으므로 방향·깊이별 반지름·간선 끝점을 추가 검사했다. 같은 토폴로지에 명시적인 ID 순서와 반지름을 적용한 3개 및 ID를 역순으로 준 3개는 양쪽 JVM과 일치했다. 작은 별 모양 그래프와 서로 다른 노드 크기로 두 가중치 기준을 별도 검증했다.
- 실제 입력 1,447개를 공개 NAPI로 다시 비교해 전부 일치했다. 1,061개는 직렬화한 바이트까지 동일했고, 386개는 구조 및 수치 비교를 통과했다. 이 결과와 합성 입력 검증은 레이아웃 엔진이 출력하는 직렬화 결과 전체를 대상으로 한다.

## 코퍼스 검증

Model parity는 원본 Java export에서 비교 가능한 1,989개의 전체 JSON을 절대오차 `1e-6`로 확인한다. 건너뛴 9개는 Java 레이아웃 파일이 없는 레이블 배치 예제 8개와 ticket 588이다. Strict phase는 고정 시드 1과 보정 패치 3개를 적용한 Java 0.12.2 기준을 사용한다. 레이블 예제 8개를 포함한 1,997개의 최종 출력과 196,407개 중간 상태를 검증하며, ticket 588은 양쪽의 예외 클래스 `UnsupportedGraphException`을 확인한다. 실행 절차는 [strict phase 검증](phase_trace_audit.md)에 있다.

각 단계의 release 바이너리로 전체 코퍼스를 다시 처리했다. 기준 실행에는 프로젝트의 strict 비교기를 사용한다. 단계별 최종 JSON과 trace 파일 이름·내용 전부가 기준 실행과 바이트 단위로 같으면 그 비교 결과를 재사용한다. 달라진 파일이 있는 모델은 공식 비교기를 직접 실행한다. 각 단계의 runner SHA-256, 비교 방식별 모델 수와 검증 결과는 [단계별 검증 CSV](optimization_0_13_0/gates.csv)에 기록한다.

## 독립 계층 병렬 레이아웃

네이티브 JSON API에서 독립 하위 그래프의 선행 작업이 끝나면 해당 부모 레이아웃을 시작한다. 원본 ElkGraph와 결과 전송은 호출 스레드가 담당한다. 사용자 콜백·프로퍼티 프록시·다른 레이아웃 제공자·트레이스·WASM은 기존 경로를 따른다. 생성 모델 40개 및 실제 모델 1,447개의 전체 출력이 기준과 일치했다.

동일 모델의 세 라운드 중앙값은 Trilateration 39.57 → 17.28 ms (-56.3%), PrintingPress-Validation 26.73 → 12.32 ms (-53.9%), PrintingPress ELKT 27.80 → 12.72 ms (-54.2%), EPlusSimulation 31.11 → 14.66 ms (-52.9%)였다. 같은 측정에서 Lean 최대 8스레드는 각각 20.07, 14.91, 14.54, 18.99 ms였다.

## RectPacking 경계 탐색

배치한 사각형의 오른쪽·아래쪽 경계를 연속 저장하고, 16개씩 묶은 최댓값으로 후보가 없는 범위를 건너뛴다. 같은 노드 핸들이 다시 나타나면 원래의 실시간 경계 조회로 전환한다. 4회 배치 회귀 테스트는 마지막 사각형 좌표 (31, 0)과 최종 크기 61 × 51을 확인한다.

직전 단계와 세 라운드 교대 측정에서 `rectpacking_xlarge` 3.233 → 3.155 ms (-2.4%)였다. 중간 크기는 0.105 → 0.103 ms (-2.1%), 큰 입력은 0.431 → 0.432 ms (+0.3%)였다. `xlarge`의 Lean 최대 8스레드 중앙값은 2.853 ms였다. 반복 횟수를 늘린 6라운드 교대 확인에서는 `rectpacking_xlarge` 3.272 → 3.086 ms (-5.7%, 6회 중 6회 단축)였다.

## 작은 그래프의 고정 비용

한 레이아웃의 바깥 호출에서 trace 디렉터리를 확인하고, trace가 꺼져 있으면 단계 이름을 만드는 문자열 할당을 생략한다. 알고리즘 메타데이터의 옵션 목록은 변경할 때 복사해 각 인스턴스의 수정 결과를 격리한다.

세 라운드 교대 측정에서 ticket 405 0.301 → 0.230 ms (-23.8%), `layered_small` 0.290 → 0.234 ms (-19.4%), `hierarchy_nested` 0.643 → 0.504 ms (-21.6%)였다. 반복 횟수를 늘린 6라운드 교대 확인에서는 `ticket 405` 0.288 → 0.206 ms (-28.6%, 6회 중 6회 단축), `routing_orthogonal` 1.654 → 1.547 ms (-6.5%, 6회 중 6회 단축)였다.

## Layered P3·P5 자료구조

기본 barycenter sweep에서 노드 ID 순서를 재사용한다. 공개 가변 접근과 지원 범위를 벗어나는 제약에서 참조 기반 경로를 사용한다. 포트 정렬 시 변경된 side를 확인하고, 직교 라우팅은 일반 구간을 연속 저장하며 임계 사이클을 분할할 때 참조 객체를 구성한다. 포트 순서, 공개 변경 및 세 슬롯 사이클 분할을 회귀 테스트로 고정했다.

세 라운드에서 P3·P5 변경 전체 적용 시 `layered_xlarge` 86.14 → 81.08 ms (-5.9%), `crossmin_layer_sweep` 1.580 → 1.447 ms (-8.5%), `routing_orthogonal` 1.893 → 1.416 ms (-25.2%)였다. 인덱스 순서 재사용만 추가한 비교에서 `layered_xlarge`는 86.45 → 81.08 ms (-6.2%)였다. 반복 횟수를 늘린 6라운드 교대 확인에서는 `routing_orthogonal` 1.512 → 1.514 ms (+0.1%, 6회 중 4회 단축), `layered_xlarge` 91.161 → 84.807 ms (-7.0%, 6회 중 6회 단축)였다. 이 확인에서 직교 라우팅은 연속 구간 저장만 추가한 비교이고, 최대 Layered 입력은 그 위에 인덱스 순서를 추가한 비교다.

## MRTree 레벨 계산과 라우팅

연속 ID의 트리는 반복형 레벨 순회와 인접 레벨 경로를 사용한다. 교차 간선에 필요한 정렬은 해당 간선이 있는 경우에 실행한다. 속성 콜백이 앞선 간선 경로를 보거나 새 간선을 추가하는 동작을 보존한다. 다중 컴포넌트 원점, 같은 표시 이름의 평행 간선, 압축된 노드의 레벨 내 위치를 Java에 맞춰 추가 비교 11개가 모두 일치했다.

라우팅 최적화 후보의 세 라운드 중앙값은 중간·큰·최대 트리에서 각각 0.222 → 0.192 ms (-13.6%), 0.920 → 0.776 ms (-15.6%), 5.343 → 4.910 ms (-8.1%)였다. 이 후보 이후 추가한 Java 기하 수정까지 포함한 비교는 전체 성능 표의 최종 바이너리에서 측정했다. 반복 횟수를 늘린 6라운드 교대 확인에서는 `mrtree_xlarge` 5.345 → 4.916 ms (-8.0%, 6회 중 6회 단축), `mrtree_large` 0.869 → 0.779 ms (-10.3%, 6회 중 6회 단축)였다.

## RectPacking 후보 선택과 블록 배치

사각형마다 후보와 필터 목록을 동적 할당하던 경로를 바꾸고, 선택한 결과에 필요한 지표를 계산한다. 블록 배치 가능성을 조사할 때 아이템을 순회해 너비·높이를 읽고, 실제 배치가 결정된 후 부모에게 알린다. 기존 동작과 배치 6,000개, 공개 필터 15,000개, 블록 검사·배치 3,500개를 비교했다. JSON 입력에서 네 열거형 옵션을 파싱하도록 메타데이터를 보완해 추가 검사에서 Java와 달랐던 34개 레이아웃이 일치했다.

반복 횟수를 늘린 6라운드 교대 확인에서는 `rectpacking_large` 0.439 → 0.395 ms (-10.0%, 6회 중 6회 단축), `rectpacking_xlarge` 3.129 → 2.990 ms (-4.4%, 6회 중 5회 단축)였다. 공개 JSON 75개 중 74개 정상 레이아웃이 원본 Java와 일치했고, 크기·간격·패딩이 모두 0인 경우 양쪽이 서로 다른 예외 타입으로 실패했다.

## 포트·간선이 많은 독립 계층

기존 진행률 계산에서 복합 자식 그래프의 노드·포트·간선 수를 함께 센다. 노드가 128개 미만이어도 독립 하위 그래프의 원소가 256개 이상이면 병렬화 후보로 검사한다. 호출자 스레드의 루트 작업은 이 추정치에서 제외한다. 92개 노드의 대조 테스트가 포트가 많은 경우의 직렬·병렬 출력 일치와 희소 입력 및 지원하지 않는 옵션의 기존 처리를 확인한다.

실제 모델 1,447개의 중앙값 합계가 직전 단계 2,113.17 → 2,094.55 ms로 바뀌었다. 같은 실행의 최대 8스레드 Lean은 2,651.03 ms였고 Rust가 1,411개에서 더 빨랐다. 6라운드에서 LineFault JSON 8.90 → 5.86 ms, LineFault ELKT 8.84 → 5.70 ms, TTE JSON 6.73 → 4.55 ms, PrintingPress-Validation 대조군 12.52 → 11.97 ms로 측정했다. 같은 조건의 평면 그래프 InverseKinematics와 Trilateration은 각각 -0.3%, +0.8%였다. 릴리스 메모리 검사는 Java 결과가 생략된 레이블 입력 8개와 명시적 예외 588을 구분하도록 고쳤다. 문서의 전체 코퍼스 명령으로 1,998개 입력의 잔존 할당 건수와 바이트 변화가 모두 0임을 확인했다.

## 최종 동일 머신 비교

표의 합성 수치는 입력별 중앙값의 산술평균이고, 실제 모델 수치는 1,447개 중앙값의 합계다. `보정 기준`은 알고리즘 기본값을 Java에 맞춘 최적화 직전 Rust 바이너리다. 최종 네이티브 Rust는 독립 계층에서 최대 8스레드를 사용한다. Native는 JSON 파싱·레이아웃·직렬화를 포함한 `rust_api`, NAPI와 Node CJS WASM은 `ELK.layout(graph)`을 측정했다.

| 측정 대상 | 입력 | 보정 기준 Rust | 최종 Rust | elk-lean | Lean / Rust | Rust가 빠른 입력 |
|---|---:|---:|---:|---:|---:|---:|
| Native 합성, Lean 최대 8 | 26 | 8.643 ms | 8.211 ms | 14.735 ms | 1.79× | 26 |
| Native 합성, 단일 JVM과 일치 | 24 | 9.221 ms | 8.744 ms | 15.389 ms | 1.76× | 24 |
| 실제 모델, Lean 1스레드 | 1,447 | 2,535.090 ms | 2,094.553 ms | 3,040.120 ms | 1.45× | 1,424 |
| 실제 모델, Lean 최대 8 | 1,447 | 2,535.090 ms | 2,094.553 ms | 2,651.034 ms | 1.27× | 1,411 |
| NAPI 합성 | 26 | — | 8.595 ms | 15.139 ms | 1.76× | 26 |
| Node CJS WASM 합성 | 26 | — | 11.321 ms | 23.870 ms | 2.11× | 26 |

합성 시나리오 26개에서 최종 Rust와 Lean은 같은 레이아웃을 생성했다. 단일 원본 Java 실행을 기준으로 한 행은 Radial의 기본 노드 순서가 달랐던 두 시나리오를 제외한다. NAPI는 양쪽 모두 최대 8스레드, WASM은 단일 스레드로 실행했다.

네이티브 CSV에는 원본 입력 경로, 입력별 중앙값, 최종 Rust와 Lean 최대 8스레드의 라운드별 평균을 기록했다. [Native 합성](optimization_0_13_0/native-synthetic.csv) · [실제 모델 1,447개](optimization_0_13_0/native-corpus.csv) · [NAPI·WASM](optimization_0_13_0/bindings-synthetic.csv) · [단계별 3라운드](optimization_0_13_0/stage-focus.csv) · [6라운드 교대 확인](optimization_0_13_0/stage-confirmation.csv)

이전 단계의 전체 코퍼스 측정에서 평면 대형 모델 세 개가 9~14% 느려, 같은 입력 네 개를 아홉 바이너리로 6라운드 다시 측정했다. 기준과 RectPacking 단계 사이의 변화는 −3.5%~+1.9%였다. [평면 그래프 재측정](optimization_0_13_0/flat-confirmation.csv)

최종 병렬화 기준에 대한 6라운드 비교도 별도 기록했다. [계층 실행 기준 재측정](optimization_0_13_0/hierarchy-confirmation.csv)

실제 코퍼스에서 Lean 최대 8스레드 대비 절대 시간 차이가 가장 많이 남은 입력은 다음과 같다.

| 입력 | Rust | Lean | 차이 |
|---|---:|---:|---:|
| `realworld/ptolemy/flattened/gr_inversekinematics_InverseKinematics.elkt` | 39.275 ms | 37.886 ms | +1.389 ms |
| `realworld/ptolemy/hierarchical/de_de_DE2.json` | 2.255 ms | 1.753 ms | +0.501 ms |
| `realworld/ptolemy/flattened/gr_robotarm_RobotArm.elkt` | 4.178 ms | 3.758 ms | +0.420 ms |

Lean이 빨랐던 36개 모델의 시간 차이 합계는 4.276 ms다. 실제 입력에서 평면 모델 14개가 2.199 ms, 계층 모델 22개가 2.077 ms를 차지했다. Ptolemy 모델 22개가 차이의 96.4%였다.

후속 프로파일링의 첫 후보는 StickyMasses다. 80개 노드·110개 간선·170개 포트가 있는 깊이 3의 계층 모델에서 같은 라운드의 Lean 대비 차이가 +0.545, +0.365, +0.139 ms로 반복됐다. 가장 큰 중앙값 차이를 보인 평면 InverseKinematics는 Rust 39.275/35.482/78.010 ms, Lean 40.198/35.938/37.886 ms로 편차가 컸다. 이 입력에서는 세 번째 라운드의 지연을 재현한 뒤 단계별 비용을 조사한다.

공개 API로 실행한 RectPacking 추가 입력 75개 중 정상 레이아웃 74개는 원본 Java와 일치했다. 노드 크기·간격·패딩이 모두 0인 나머지 입력은 양쪽이 거부하며 예외 타입이 다르다. RectPacking 열거형은 Java 이름과 ASCII 순번 문자열을 인식한다. Java가 허용하는 전각 숫자 등의 순번은 별도로 지원하지 않는다. MRTree는 세 크기 및 방향·압축 설정을 바꾼 교차 간선 8개를 포함해 11/11개가 원본 Java와 일치했다.

## 배포 경로 및 메모리 검증

Apple M1용 NAPI와 Web·Node CJS WASM에서 각각 Java 기준 550/550개가 일치했다. Vitest 64개와 JS 패키지의 npm pack dry-run을 통과했다. 정적 메타데이터·단계 배선 12개와 재귀 레이아웃 60 ms 예산 8개를 통과했다. 릴리스 빌드에서 실제 모델 1,998개의 반복 실행 후 남은 요청별 할당 증가는 0바이트·0건이었다.

## Track A Phase 1: Layered P3·P5 심화 최적화 (2026-12-01)

- **측정 환경**: Mac mini `Macmini9,1`, Apple M1 (4P+4E), RAM 8 GB, macOS 27.2 (`26B123`), Rust 1.97.1 (`release`, `--features mimalloc-alloc`), 단일 스레드 Layered 경로. 기준 바이너리 `c7279b48`과 3라운드 교대 A/B 측정.
- **주요 변경**:
  - `CrossMinSnapshot`: `node_output_port_count`, `node_is_pure_ew_io`, `live_ports_side_dirty`, `hyperedges_self_contained`, `ns_metadata_complete` 및 선택적 N/S 메타데이터 수집(`build_with_options`)을 추가하고 `port_owner` 센티넬을 `u32::MAX`로 보정했다.
  - `GraphInfoHolder`: Barycenter에서 `hyperedges_self_contained` 및 `ns_metadata_complete` 그래프까지 `deferred_port_sync`를 확장하고 불필요한 N/S `ArenaSync` 구축을 생략했다.
  - `AbstractBarycenterPortDistributor` / `BarycenterHeuristic`: 스택 캐시 포트 정렬(`[(u32, f64); 16]` + 정렬 상태 무쓰기 검사), `copy_port_ranks_into` 무할당 복사, `node_is_pure_ew_io` 직접 슬라이스 순회, 무잠금 N/S 포트 분배 경로를 구현했다.
  - `HyperedgeCrossingsCounter` / `CrossingsCounter`: 레이어 쌍 정적 하이퍼에지 CSR 캐시(`HyperedgeLayerCache`)와 `count_crossings_flats`/`count_crossings_snap`, 분기 제거 1-indexed BJM 트리, 63비트 패킹 코너 정렬, 무잠금 in-layer·N/S 교차 계수를 구현했다.
  - `OrthogonalRoutingGenerator` / `HyperEdgeCycleDetector`: `ActiveSeg` 충돌 구간 사전 계산 및 simple 구간 스윕 분기 호이스팅, `sort_neighbors` O(n+E) 2-pass CSR 카운팅 전치를 적용했다.
- **3라운드 교대 A/B 중앙값 (`c7279b48` → Phase 1)**:
  - `layered_xlarge` (`rust_native`): `75.847 → 68.253 ms` (**-10.01%**)
  - `routing_polyline`: `1.159 → 1.044 ms` (**-9.87%**) · `routing_orthogonal`: `1.246 → 1.144 ms` (**-8.21%**) · `crossmin_layer_sweep`: `1.265 → 1.186 ms` (**-6.25%**) · `routing_splines`: `1.956 → 1.845 ms` (**-5.68%**)
  - Ptolemy 대형 모델 (`rust_api`): `InverseKinematics` `30.537 → 21.059 ms` (**-31.04%**), `Starmac` `19.958 → 14.044 ms` (**-29.63%**), `Trilateration` `34.675 → 25.575 ms` (**-26.24%**), `EPlusSimulation` `23.200 → 17.925 ms` (**-22.74%**), `StickyMasses` `5.047 → 3.989 ms` (**-20.96%**), `RobotArm` `3.543 → 3.316 ms` (**-6.42%**), `DE2` `1.607 → 1.519 ms` (**-5.44%**)
- **검증**: `cargo build --workspace` / `cargo clippy --workspace --all-targets -- -D warnings` / WASM(기본·`+simd128`) 경고 0건; `cargo test --workspace` **1,193 passed / 0 failed / 2 ignored** (회귀 단위 테스트 2건 추가); Model parity **1,989/1,989** (`drift=0`, `skipped=9`, `errors=0`); Strict phase-step trace **1,997 정상 + 1 예상 예외, 196,407단계 전체 직접 비교 일치** (`failed_models=0`); 전체 1,998모델 릴리스 `memory_allocations` 잔존 0B·0건; recursive 60 ms 예산 8/8 통과(최대 1.63 ms); 2라운드 독립 코드리뷰(`pro`) CLEAN.

## Track A Phase 2: Force·Stress 단일 스레드 SIMD·CSR 최적화 (2026-12-01)

- **측정 환경**: Mac mini `Macmini9,1`, Apple M1 (4P+4E), RAM 8 GB, macOS 27.2 (`26B123`), Rust 1.97.1 (`release`, `--features mimalloc-alloc`), 단일 스레드 Force/Stress 경로. Phase 1 바이너리(`7ad5463f`)와 5라운드 교대 A/B 측정.
- **주요 변경**:
  - `FruchtermanReingoldModel` / `AbstractForceModel`: `identity_node_ids && bendpoints.is_empty()` 경로에서 `O(V^2)` 밀집 `adjacency` 할당·스캔을 `O(E log E)` 희소 상삼각 CSR 구축으로 대체하고(`initialize_without_adjacency`, fallback 시 `adjacency_ready`로 지연 계산), `process_repulsion_run_uniform`의 NEON·WASM `simd128` 4× 언롤(8원소/반복) + x86_64 SSE2 2× 언롤(스택 `_mm_storeu_pd` 제거) + `[ax, ay]` 패킹 벡터 누산으로 100% 비트 일치 IEEE-754 패리티를 유지했다. (단일 `fdiv` 근사는 300회 반복에서 국소 최솟값 드리프트가 확인되어 제외했다.)
  - `StressMajorization` / `StressLayoutProvider`: `Vec<Vec<_>>` 인접 리스트를 평탄 CSR로 전환하고, 균일 간선 길이 BFS에 홉별 거리·가중치 조회 테이블을 도입해 `O(V^2)` 나눗셈을 `O(diameter)`로 축소했다. 미도달 거리를 Java와 동일한 `Integer.MAX_VALUE`로 맞추고, 불변 `weight_sums` 사전 계산, 단일 `0..n` 정렬 패스, 단일 `fdiv` (`s = d / sd`, 14자리 정밀도 일치) + 병렬 벡터 누산기(`ax0/1`, `ay0/1`, `vs0..3`)를 NEON·SSE2·WASM `simd128`에 모두 적용했다. `StressLayoutProvider`의 불필요한 `properties().clone()`도 제거했다.
- **5라운드 교대 A/B 중앙값 (`7ad5463f` → Phase 2, 전 6시나리오 5/5 승)**:
  - `force_medium`: `0.802 → 0.761 ms` (**-5.16%**) · `force_large`: `3.425 → 3.291 ms` (**-3.92%**) · `force_xlarge`: `31.421 → 30.442 ms` (**-3.12%**)
  - `stress_medium`: `1.129 → 1.022 ms` (**-9.44%**) · `stress_large`: `4.556 → 4.263 ms` (**-6.44%**) · `stress_xlarge`: `46.042 → 41.255 ms` (**-10.40%**, StressMajorization 단독 `14.62 → 10.81 ms`, **-26.0%**)
- **검증**: `cargo build --workspace` / `cargo clippy --workspace --all-targets -- -D warnings` / `x86_64-apple-darwin` Clippy / WASM(기본·`+simd128`) 경고 0건; `cargo test --workspace` **1,197 passed / 0 failed / 2 ignored** (회귀 테스트 4건 추가); Model parity **1,989/1,989** (`drift=0`, `skipped=9`, `errors=0`); Strict phase-step trace **1,997 정상(`byte_certified=1,996` + `directly_compared=1`) + 1 예상 예외, 196,407단계 일치** (`failed_models=0`); 릴리스 `memory_allocations` 잔존 0B·0건; 2라운드 독립 코드리뷰(`pro`) CLEAN(잔여 이슈 0건).

## Track A Phase 3: RectPacking·MRTree·공통 고정 오버헤드 최적화 (2026-12-01)

- **측정 환경**: Mac mini `Macmini9,1`, Apple M1 (4P+4E), RAM 8 GB, macOS 27.2 (`26B123`), Rust 1.97.1 (`release`, `--features mimalloc-alloc`), 단일 스레드 `rust_native` 26 합성 시나리오 (`10` 반복 / `3` 워밍업). Phase 2 바이너리(`802ad89e`)와 5라운드 교대 A/B 측정.
- **주요 변경**:
  - `RectPacking` (`calculations.rs`, `area_approximation.rs`): `PlacedRects::shifted_coordinate`를 16원소 리프 블록 기반 바텀업 이진 세그먼트 최대값 트리(`O(log N)`)로 전환했다. 부동소수점 뺄셈 반올림 동률(`idx < closest_idx`) 및 비유한값 정확 선형 폴백으로 100% 비트 일치 패리티를 유지하고, 중복 노드 집합을 `FxHashSet`으로 교체했다(단위 테스트 3건 추가).
  - `NodeMicroLayout` / `NodeDimensionCalculation` / `ElkNodeAdapter` (`org.eclipse.elk.alg.common`, `org.eclipse.elk.core`): 포트·레이블·하위 노드가 없는 단순 리프 노드의 `process_node`·포트 레이블 배치·마진 계산을 단일 `RefCell` 대여로 단축(`calculate_label_and_node_sizes_for_elk`, `calculate_node_margins_for_elk`)하고, `ElkNodeAdapter::sort_port_list_by`에서 0/1포트 조기 반환 및 비교자 실행 전 대여 해제를 적용했다(`NodePortList::reorder_by_indices`).
  - `RecursiveGraphLayoutEngine` / `DeprecatedLayoutOptionReplacer` / `LayoutAlgorithmResolver` / `LayoutOptionValidator` / `ElkUtil` / `MapPropertyHolder`: 빈 속성맵 조기 반환, `DeprecatedLayoutOptionReplacer`·`LayoutAlgorithmResolver`·`LayoutOptionValidator` 기본 경로(`!validate_graph`) 단일 순회 융합 및 리졸버 오류 우선 보고, `LayoutOptionValidator` 비-프록시 무할당 순회, `recursive_trace` 비활성 시 `format!` 할당 제거, `MapPropertyHolder::copy_properties` 임시 맵 복제 제거 및 `is_empty()` 추가.
  - `Layered::ElkGraphImporter`: `node_map`/`port_map`/`label_map`/`cb_group_model_orders`를 `FxHashMap`/`FxHashSet`으로 전환하고 `parent_needs_model_order`를 그래프당 1회 캐싱했다. `transform_node`의 임시 `MapPropertyHolder` 복제 제거, 빈 속성맵 fast path, `GRAPH_PROPERTIES` 변경 시에만 쓰기, 리프 노드의 중첩 그래프 속성 조회 생략을 적용했다.
  - `MRTree`: `TNode::direct_children`을 `Weak<Mutex<TNode>>`로 전환해 강한 노드 순환 참조와 재귀 `Arc::drop_slow`를 제거하고 `TEdge::set_target` 및 `outgoing_edges_mut()` dirty 추적으로 저수준 API 일관성을 보장했다(회귀 테스트 추가). `ElkGraphImporter`의 임시 `MapPropertyHolder`/`KVectorChain` 복제 제거, `ComponentsProcessor::split` 포인터 키 `O(E)` 단일 패스 간선 분할(중복 ID 회귀 테스트 추가) 및 `shift_graph_in_place`, `EdgeRouter` 수평 2차 `x` 동률 기준 보존·단일 수신 간선 정렬 생략, 크레이트 전반 `FxHashMap`/`FxHashSet` 전환을 반영했다.
- **5라운드 교대 A/B 중앙값 (`802ad89e` → Phase 3, 전 26/26 시나리오 개선: 25개 5/5 승, 1개 4/5 승)**:
  - `rectpacking_medium`: `0.068 → 0.021 ms` (**-69.44%**, 3.27×) · `rectpacking_large`: `0.285 → 0.084 ms` (**-70.45%**, 3.38×) · `rectpacking_xlarge`: `2.093 → 0.533 ms` (**-74.54%**, 3.93×)
  - `mrtree_medium`: `0.141 → 0.066 ms` (**-52.95%**, 2.13×) · `mrtree_large`: `0.542 → 0.239 ms` (**-55.88%**, 2.27×) · `mrtree_xlarge`: `2.945 → 1.264 ms` (**-57.07%**, 2.33×)
  - `radial_medium`: `0.069 → 0.032 ms` (**-52.83%**, 2.12×) · `radial_large`: `0.261 → 0.119 ms` (**-54.28%**, 2.19×) · `radial_xlarge`: `1.361 → 0.654 ms` (**-51.94%**, 2.08×)
  - `layered_small`: `0.265 → 0.183 ms` (**-30.81%**) · `layered_medium`: `1.388 → 1.073 ms` (**-22.68%**) · `layered_large`: `6.403 → 5.459 ms` (**-14.74%**) · `layered_xlarge`: `69.921 → 65.207 ms` (**-6.74%**)
  - `routing_polyline` -16.76% · `routing_orthogonal` -15.47% · `routing_splines` -17.99% · `crossmin_layer_sweep` -16.66% · `crossmin_none` -21.67% · `hierarchy_flat` -13.97% · `hierarchy_nested` -22.20%
  - **26개 합성 평균**: `6.735 → 6.198 ms` (**-7.98%**, 합계 `175.120 → 161.152 ms`)
- **검증**: `cargo build --workspace` / `cargo clippy --workspace --all-targets -- -D warnings` / WASM(기본·`+simd128`) 경고 0건; `cargo test --workspace` **1,202 passed / 0 failed / 2 ignored** (회귀 테스트 5건 추가); Model parity **1,989/1,989** (`drift=0`, `skipped=9`, `errors=0`, `total_diffs=0`); Strict phase-step trace **1,997 정상(`byte_certified=1,996` + `directly_compared=1`) + 1 예상 예외, 196,407단계 일치** (`failed_models=0`); 전체 1,998모델 릴리스 `memory_allocations` 잔존 0B·0건(78.53s); recursive 60 ms 예산 8/8 통과(최대 3.40 ms); 2라운드 독립 코드리뷰(`pro`) CLEAN.

## Track A Phase 4: NAPI·WASM 직접 바이너리 I/O 및 할당기 고도화 (2026-12-01)

- **측정 환경**: Mac mini `Macmini9,1`, Apple M1 (4P+4E), RAM 8 GB, macOS 27.2 (`26B123`), Rust 1.97.1 (`fat LTO`, `codegen-units = 1`, `strip = "symbols"`, WASM `+simd128` + `wasm-opt -O3`), Node `v24.22.1`, 26 합성 시나리오 (`10` 반복 / `3` 워밍업). Phase 3 배포 번들(`d9ad1c31`)과 5라운드 교대 A/B 측정.
- **주요 변경**:
  - **ELKB v1 콤팩트 바이너리 그래프 프로토콜 (`binary_api.rs`, `binary-codec.js`, `org-eclipse-elk-napi`, `org-eclipse-elk-wasm`)**: 일반 ELK 그래프(`optionsJson === '{}'`, 문자열 ID, 기본 키 + 원시 사용자 속성)를 `JSON.stringify → serde_json::Value DOM → JSON 스트리밍 → JSON.parse` 없이 고정폭 리틀엔디안 바이너리 레코드와 UTF-8 문자열 테이블로 직접 전송하고 `ElkGraph`를 즉시 구축한다. JS 측에서 `idMap`으로 간선 끝점을 직접 `(idx << 1) | is_port` 인덱스로 해석해 Rust 측 해시맵 조회를 제거하고, `normalize_output_f64`로 JSON 출력과 비트 일치 수치를 반환한다. 좌표 모드 오버라이드(`JSON_SHAPE_COORDS`/`JSON_EDGE_COORDS`), 내부 셀프루프, `nodeSize.constraints`(`PORTS+PORT_LABELS`), passthrough 압축, 사용자 지정 섹션·`__proto__`·비원시 속성 등은 `STATUS_FALLBACK_JSON` 또는 JS 사전 감지로 `layout_json`에 무손실 폴백한다.
  - **WASM 할당기 분리 (`WasmSmallBinAlloc`)**: `+simd128` 빌드에서 `hashbrown` 제어 테이블이 요구하는 `align == 16`을 `align <= 8` 빈과 분리해(8바이트 12클래스 `16..=1024 B` + 16바이트 `clz` 8클래스 `32..=4096 B`) `dlmalloc::memalign` 단편화 없이 해시 테이블을 캐싱했다(컴파일 타임 `const` 불변식 검증 포함).
  - **WASM 선형 메모리 재사용 I/O (`wasm_memory`, `io_input_ptr`, `io_output_ptr`, `layout_json_io`, `layout_binary_io`)**: `IO_IN`/`IO_OUT` 4 MiB 상한 재사용 버퍼(`std::mem::take`로 `wasm32` 트랩 시 `RefCell` 오염 방지)와 `layout_json_into`/`try_transfer_and_serialize_into` 직접 스트리밍을 도입하고, JS(`load-wasm.js`, `binary-codec.js`, `index.browser.js`, `elk-worker.js`, `elk-worker.browser.js`)에서 `WeakMap` 기반 선형 메모리 뷰 캐싱(`memory.grow` 시 자동 갱신)으로 호출당 버퍼 복사·래퍼 할당을 제거했다.
- **5라운드 교대 A/B 중앙값 (`d9ad1c31` → Phase 4, 26 합성 시나리오)**:
  - **`elk_napi` (`ELK.layout`, 25/26 개선)**: 평균 `7.140 → 6.189 ms` (**-13.33%**, 1.15×, 합계 `185.653 → 160.908 ms`, `rust_native` `6.198 ms`와 동급 달성)
    - `layered_xlarge`: `72.217 → 63.732 ms` (**-11.75%**, 5/5 승) · `force_xlarge`: `31.993 → 29.125 ms` (**-8.96%**, 5/5 승) · `stress_xlarge`: `42.341 → 39.098 ms` (**-7.66%**, 5/5 승)
    - `mrtree_xlarge`: `4.238 → 2.440 ms` (**-42.43%**, 1.74×) · `radial_xlarge`: `3.569 → 1.364 ms` (**-61.78%**, 2.62×) · `rectpacking_xlarge`: `1.476 → 0.958 ms` (**-35.09%**, 1.54×)
  - **`elk_wasm` (`ELK.layout`, 26/26 개선, 회귀 0건)**: 평균 `9.176 → 7.722 ms` (**-15.84%**, 1.19×, 합계 `238.572 → 200.771 ms`, `WASM/NAPI = 1.248×`)
    - `layered_xlarge`: `95.149 → 83.320 ms` (**-12.43%**) · `force_xlarge`: `40.315 → 34.368 ms` (**-14.75%**, 5/5 승) · `stress_xlarge`: `51.819 → 47.802 ms` (**-7.75%**, 5/5 승)
    - `mrtree_xlarge`: `6.289 → 2.801 ms` (**-55.46%**, 2.25×) · `radial_xlarge`: `4.774 → 1.589 ms` (**-66.72%**, 3.00×) · `rectpacking_xlarge`: `1.964 → 1.041 ms` (**-47.00%**, 1.89×)
  - **`raw_napi` (`layout_json`)**: 평균 `6.377 → 6.330 ms` (**-0.73%**) · **`raw_wasm` (`layout_json`)**: 평균 `8.662 → 8.644 ms` (**-0.21%**)
- **검증**: `cargo build --workspace` / `cargo clippy --workspace --all-targets -- -D warnings` / WASM(기본·`+simd128`) 경고 0건; `cargo test --workspace` **1,205 passed / 0 failed / 2 ignored** (Rust `binary_api` 테스트 3건 추가); Model parity **1,989/1,989** (`drift=0`, `skipped=9`, `errors=0`, `total_diffs=0`); Strict phase-step trace **1,997 정상(`byte_certified=1,996` + `directly_compared=1`) + 1 예상 예외, 196,407단계 일치** (`failed_models=0`); 전체 1,998모델 릴리스 `memory_allocations` 잔존 0B·0건(74.92s); Vitest **70/70** (`testBinaryProtocol.test.js` 6건 추가, WASM 20회 반복 메모리 증분 0B, 오류 복구·재진입·`__proto__`·응답 경계 검증 포함); 3-way JS parity (`--require-java`, `elkjs 0.12.2` + Java `0.12.2`) **NAPI · Web WASM · Node CJS WASM 각 550/550 Java 일치 (`PASS 547 + ELKJS_DRIFT 3`, failures 0)**; 2라운드 독립 코드리뷰(`pro`) CLEAN.

## Track A Phase 5: 독립 계층 영구 워커 풀 및 안전 옵션 허용 목록 확장 (2026-12-02)

- **측정 환경**: Mac mini `Macmini9,1`, Apple M1 (4P+4E), RAM 8 GB, macOS 27.2 (`26B123`), Rust 1.97.1 (`release`, `--features mimalloc-alloc`), 실제 모델 1,447개 코퍼스(`.elkt` 898 + `.json` 550 - ticket 588, `3` 반복 / `1` 워밍업). Phase 4(`66dd2ab0`)와 3라운드 교대 A/B 측정.
- **주요 변경 (`org.eclipse.elk.alg.layered/independent_hierarchy.rs`)**:
  - **지연 생성·상한 영구 워커 풀 (`OnceLock<PersistentPool>`)**: 호출당 `thread::Builder::spawn_scoped` 생성·파기 오버헤드를 제거하고 최대 `min(available_parallelism, 8) - 1`개의 `"elk-hier-worker"` 워커 스레드를 영구 유지한다. 세션별 `SessionQueue`/`SessionDone`/`SessionGuard`(미점유 디스패치 취소 → 큐 닫기 → `active_workers == 0` 대기 → `Arc::strong_count == 1` 완료 대기)와 `WorkerExitGuard`(`impl Drop`)로 예외 언와인드 시에도 모든 `ElkLayered`·`LGraphRef`·`Session` 할당이 호출 스레드 반환 전 결정적으로 해제된다(요청 후 잔존 0B). `collect()`는 자식 재귀 전 `node_mut` 대여를 선해제한다.
  - **단일 평면 안전 옵션 허용 목록 확장**: 계층 간 훅(`scaleFactor`, `noLayout`, `insideSelfLoops.*`, `topdownLayout`, `interactive*`, `partitioning`)은 기존처럼 fail-closed로 차단하면서, 단일 평면 로컬 옵션(`org.eclipse.elk.randomSeed` — 기존 629개 `.elkt`/`.elkg` 계층 모델의 직렬 폴백 원인 해소, `padding`, `aspectRatio`, `separateConnectedComponents`, `contentAlignment`, `nodeSize.*`, `port.borderOffset`, `portAlignment.*`, `edge.thickness`, `spacing.*`, 정식 `org.eclipse.elk.alg.layered.*` 14종)을 허용 목록에 추가하고 회귀 테스트 2건을 보강했다.
- **3라운드 교대 A/B 중앙값 (`66dd2ab0` → Phase 5, 실제 모델 1,447개, `rust_api`)**:
  - **1,447모델 총합**: `1,664.132 → 1,490.998 ms` (**-10.40%**, **1.116×**, `1,138/1,447` 개선)
  - 주요 Ptolemy 계층 모델(`.elkt` 신규 병렬화 및 영구 풀 효과):
    - `Trilateration`: `28.406 → 15.008 ms` (**-47.17%**, 3/3)
    - `PrintingPress`: `21.362 → 9.583 ms` (**-55.14%**, 3/3)
    - `EPlusSimulation`: `24.313 → 12.658 ms` (**-47.94%**, 3/3)
    - `PrintingPress-Validation`: `20.670 → 9.725 ms` (**-52.95%**, 3/3)
    - `InverseKinematics`: `18.336 → 11.435 ms` (**-37.64%**, 3/3)
    - `TREXNoNetworkAllDigital`: `10.916 → 4.410 ms` (**-59.60%**, 3/3)
    - `Intersections`: `10.813 → 4.895 ms` (**-54.73%**, 3/3)
    - `Starmac`: `12.455 → 7.256 ms` (**-41.74%**, 3/3)
    - `CounterMachine`: `9.629 → 4.799 ms` (**-50.17%**, 3/3)
    - `TREX`: `8.987 → 4.250 ms` (**-52.71%**, 3/3)
    - `Controller.json` (기존 병렬 모델): `5.592 → 2.483 ms` (**-55.60%**)
- **검증**: `cargo build --workspace` / `cargo clippy --workspace --all-targets -- -D warnings` / `wasm32-unknown-unknown` 경고 0건; `cargo test --workspace` **1,207 passed / 0 failed / 2 ignored** (단위 테스트 2건 추가); Model parity **1,989/1,989** (`drift=0`, `skipped=9`, `errors=0`, `total_diffs=0`); Strict phase-step trace **1,997 정상(`byte_certified=1,996` + `directly_compared=1`) + 1 예상 예외, 196,407단계 일치** (`failed_models=0`); 전체 1,998모델 릴리스 `memory_allocations` 잔존 0B·0건(93.54s); 2라운드 독립 코드리뷰(`pro`) CLEAN.

## Track B Phase 6: `MapPropertyHolder` 소형 인라인·언박싱 및 `EnumSet` 비트셋 전환 (`0.13.0`, 2026-12-02)

- **버전 승격**: `scripts/bump_version.py 0.13.0`으로 워크스페이스·npm 전체를 `0.13.0`으로 일괄 승격(`--check = 0.13.0`). 공개 JSON API · `elk-layout` facade · `@openedges/elk-layout` npm API 100% 호환 유지.
- **측정 환경**: Mac mini `Macmini9,1`, Apple M1 (4P+4E), RAM 8 GB, macOS 27.2 (`26B123`), Rust 1.97.1 (`release`, `--features mimalloc-alloc`), 실제 모델 1,447개(3라운드 교대 A/B) 및 26 합성 시나리오(5라운드 교대 A/B). Phase 5(`faa78830`) 대비 측정.
- **주요 변경**:
  - **경량 `PropertyId` (16B on 64-bit / 8B on `wasm32`, `org.eclipse.elk.graph/properties/mod.rs`)**: `NonNull<u8>` + MSB 소유 태그 `len_and_tag`로 정적 `&'static str` 키를 0-할당 복사하고, 길이 우선 → 포인터 동등성 우선 `fast_eq_str`로 1~2사이클 비교를 구현했다.
  - **`PropertyValue` 언박싱 + 16B `UnsafeCell` 인라인 저장소**: 빈출 원시 타입(`Bool`, `Int`, `Usize`, `Float`)을 vtable·`Drop`·`Arc` 없이 직접 저장하고, `!needs_drop` 16B/8B 정렬 타입(모든 ELK 열거형, `EnumSet<T>`, `KVector`)은 무소멸 `InlineCopyValue`, `needs_drop` 16B/8B 정렬 타입(`Origin`, `Arc<Mutex<...>>`, `wasm32` `String`/`Vec`)은 `InlineValue`(`UnsafeCell<[MaybeUninit<u8>; 16]>`로 `!Freeze` 내부 가변성 건전성 보장)에 인라인 저장해 `Arc::new` 할당을 제거했다.
  - **`MapPropertyHolder` 4단계 컨테이너 (`Empty` / `One` / `Small(Vec, <= 8)` / `Map(Box<FxHashMap>)`)**: 0~1개 속성 요소의 힙 할당을 완전 제거하고 2~8개 속성은 캐시 친화적 선형 탐색으로 처리하며, `get_all_properties()` 대신 무할당 `iter()` / `get_value()` / `set_property_value()` / `set_property_any_id()` API로 워크스페이스 7개 호출부를 전환했다.
  - **`EnumSet<T>` `u64` 비트셋 전환 (`org.eclipse.elk.core/util/mod.rs` 및 핫 열거형 9종)**: 기존 `BTreeSet<T>` 힙 할당을 8B `Copy` `u64` 비트마스크 + `cttz`/`blsr` `O(popcount)` 이터레이터로 교체하고(`Ord` 순회 순서 100% 보존, `assert!(idx < 64 && idx < variants.len())`), 핫 열거형 9종에 O(1) `variant_index` 오버라이드를 추가했다.
- **교대 A/B 결과 (`faa78830` → Phase 6)**:
  - **실제 모델 1,447개 (3라운드 교대, `rust_api`)**: 총합 `1,477.088 → 1,431.196 ms` (**-3.11%**, **1.032×**, **`1,121/1,447` 개선**) (`InverseKinematics.json` -12.63%, `EPlusSimulation` -14.20%, `Trilateration` -13.54%, `CoSimulation` -13.58%, `OptimizationAdvisor` -16.16%).
  - **26 합성 시나리오 (5라운드 교대, `rust_native`)**: `mrtree_medium` **-10.71%**, `mrtree_large` **-10.72%**, `mrtree_xlarge` **-10.11%** (`1.089 ms`), `stress_large` **-5.60%**, `layered_small` **-3.58%**, `hierarchy_nested` **-3.04%**, `crossmin_layer_sweep` **-2.13%**, `force_large` **-1.99%**, `layered_large` **-1.31%** (5/5 승), `force_xlarge` **-1.23%**.
- **검증**: `cargo build --workspace` / `cargo clippy --workspace --all-targets -- -D warnings` / WASM(기본·`+simd128`) 경고 0건; `cargo test --workspace` **1,214 passed / 0 failed / 2 ignored** (단위 테스트 7건 추가); Model parity **1,989/1,989** (`drift=0`, `skipped=9`, `errors=0`, `total_diffs=0`); Strict phase-step trace **1,997 정상(`byte_certified=1,996` + `directly_compared=1`) + 1 예상 예외, 196,407단계 일치** (`failed_models=0`); 전체 1,998모델 릴리스 `memory_allocations` 잔존 0B·0건(86.14s); 독립 코드리뷰(`pro`) 3회전 CLEAN.

## Track B Phase 7: `layout_json` Zero-DOM 스트리밍 임포터·직렬화 (`0.13.0`, 2026-12-02)

- **측정 환경**: Mac mini `Macmini9,1`, Apple M1 (4P+4E), RAM 8 GB, macOS 27.2 (`26B123`), Rust 1.97.1 (`release`, `--features mimalloc-alloc` 및 fat LTO NAPI/WASM `+simd128` + `wasm-opt -O3`), Node `v24.22.1`. `rust_api`는 Phase 6(`6ca1cff9`) 대비(1,447모델 3라운드 교대 · 26합성 5라운드 교대), JS(`raw_napi`/`raw_wasm`/`elk_napi`/`elk_wasm`)는 Phase 4 번들(`66dd2ab0`) 대비 5라운드 교대 측정(Phase 5~7 누적).
- **주요 변경 (`org.eclipse.elk.graph.json/stream_json.rs`, `layout_api.rs`, `json_importer.rs`)**:
  - **100% Safe Zero-DOM RFC 8259 단일 패스 스캐너 (`JsonScanner` + `StreamGraph<'a>`)**: `layout_json` / `layout_json_into` 경로에서 `serde_json::Value` DOM 트리 할당·파기를 제거하고, 플랫 풀(`Vec<SNode>`, `Vec<SPort>`, `Vec<SEdge>`, `Vec<SLabel>`, `Vec<RawOpt>`)에 zero-copy 문자열 슬라이스(`Cow<'a, str>`)로 파싱한다. 미지원 필드·비문자열 ID·프리미티브 간선·사전 작성 섹션·사용자 지정 속성·비어있지 않은 `options_json` 등은 즉시 `FallbackToDom`으로 기존 DOM 경로에 무손실 폴백한다(`is_empty_options_json` 고속 검사 포함).
  - **2패스 DFS 전위 순회 간선 부착 및 옵션 파싱 (`attach_edges_dfs`, `StreamOptionSetter`)**: 루트 자손 노드·포트 ID를 `FxHashMap`에 인덱싱한 뒤 DOM 임포터와 동일한 DFS 전위 순회 순서로 간선 끝점·컨테이너를 결정하고, `layoutOptions`는 키 사전순 정렬 + 스칼라 값 캐시로 동일 키/값 반복 파싱을 제거했다. `RetrySequentially` 시에도 DOM 폴백 없이 동일 스트리밍 그래프를 직렬 재실행한다.
  - **직접 사전순 JSON 스트리밍 직렬화 (`can_stream_output` + `write_json_*`)**: 레이아웃 완료 후 좌표 모드 오버라이드(`JSON_SHAPE_COORDS`/`JSON_EDGE_COORDS`), uncontained 루트 셀프루프(`!has_container`), `incomingSections`/`outgoingSections`, passthrough 압축(`ports_len > 0 && children_len == 1`) 등 특수 케이스만 DOM 경로로 폴백하고, 나머지 >99% 모델은 `json_importer.rs`의 검증된 직렬화 헬퍼를 재사용해 DOM 출력과 **바이트 단위 일치**(1,997모델 중 1,996모델 바이트 일치)로 직접 출력한다.
- **교대 A/B 결과**:
  - **실제 모델 1,447개 (`rust_api`, 3라운드 교대, Phase 6 → Phase 7)**: 총합 **`1,537.783 → 1,309.434 ms` (-14.85%, 1.174×, `1,418/1,447` 개선)** (`Trilateration` `14.431 → 10.394 ms` -27.97%, `PrintingPress-Validation` -25.01%, `Starmac` -29.87%, `Intersections` -36.08%, `EPlusSimulation` -18.36%).
  - **26 합성 시나리오 (`rust_api`, 5라운드 교대, Phase 6 → Phase 7, 25/26 개선, 20/26 5/5 승)**: 평균 **`6.420 → 6.018 ms` (-6.26%, 합계 `166.924 → 156.478 ms`)** (`layered_xlarge` `66.456 → 61.637 ms` -7.25% 5/5, `mrtree_xlarge` -36.22% 5/5, `radial_xlarge` -43.82% 5/5, `rectpacking_xlarge` -44.00% 5/5, `force_large` -10.08% 5/5, `hierarchy_nested` -10.92% 5/5).
  - **JS 5라운드 교대 A/B (Phase 4 번들 → Phase 7 번들, Phase 5~7 누적, 26 합성)**:
    - `raw_napi` (`layout_json`, 25/26 개선): 평균 **`8.546 → 7.224 ms` (-15.46%, 1.18×)** (`rectpacking_xlarge` -64.28%, `mrtree_xlarge` -56.91%, `radial_xlarge` -56.22%, `hierarchy_nested` -65.41%).
    - `raw_wasm` (`layout_json`, 24/26 개선): 평균 **`14.150 → 12.045 ms` (-14.88%, 1.17×)** (`layered_small` -58.20%, `mrtree_medium` -75.61%, `mrtree_xlarge` -52.64%, `radial_xlarge` -46.29%, `rectpacking_xlarge` -42.92%).
    - `elk_napi` (`ELK.layout`): 평균 **`7.541 → 7.193 ms` (-4.62%, 1.05×)**.
    - `elk_wasm` (`ELK.layout`, 24/26 개선, Phase 6 32-bit `String`/`Vec` 인라인 효과 합산): 평균 **`12.429 → 9.836 ms` (-20.86%, 1.26×)** (`layered_xlarge` -10.50%, `stress_xlarge` -30.74%, `mrtree_xlarge` -61.90%, `radial_xlarge` -64.57%, `rectpacking_xlarge` -65.23%).
- **검증**: `cargo build --workspace` / `cargo clippy --workspace --all-targets -- -D warnings` / WASM(기본·`+simd128`) 경고 0건; `cargo test --workspace` **1,216 passed / 0 failed / 2 ignored** (회귀 테스트 포함 `stream_json` 테스트 추가); Model parity **1,989/1,989** (`drift=0`, `skipped=9`, `errors=0`, `total_diffs=0`); Strict phase-step trace **1,997 정상(`byte_certified=1,996` + `directly_compared=1`) + 1 예상 예외, 196,407단계 일치** (`failed_models=0`); 전체 1,998모델 릴리스 `memory_allocations` 잔존 0B·0건(71.11s); Vitest **70/70** (WASM 20회 메모리 증분 0B); 3-way JS parity(`--require-java`, `elkjs 0.12.2` + Java `0.12.2`) **NAPI · Web WASM · Node CJS WASM 각 550/550 Java 일치 (`PASS 547 + ELKJS_DRIFT 3`, failures 0)**; 독립 코드리뷰(`pro`) 2회전 CLEAN.

## Track B Phase 8: `LGraph` 네이티브 Zero-Copy 아레나 및 Layered 파이프라인 전환 (`0.13.0`, 2026-12-02)

- **측정 환경**: Mac mini `Macmini9,1`, Apple M1 (4P+4E), RAM 8 GB, macOS 27.2 (`26B123`), Rust 1.97.1 (`release`, `--features mimalloc-alloc` 및 fat LTO NAPI/WASM `+simd128` + `wasm-opt -O3`), Node `v24.22.1`. Phase 7(`38873c49`) 대비 교대 A/B 측정 (`rust_native`/`rust_api` 26 합성 5라운드, 1,447 실제 모델 `rust_api` 3라운드, JS 모드별 7라운드).
- **주요 변경**:
  - **WP 8.1 (`elk_mutex.rs`, `l_port.rs`, `l_edge.rs`)**: 단일 스레드 `wasm32`(`not(target_feature = "atomics")`)에서 `elk_mutex::Mutex`를 무잠금 `RefCell` 백엔드로 전환하고(`.wasm` 5.76 MB), `LPort`/`LEdge`에 소유 노드 포인터 캐시(`owner_node_ptr`/`source_node_ptr`/`target_node_ptr`)를 추가해 `LEdge::is_self_loop()`를 2명령 고속 거부(일치 시 `Weak::upgrade` + `Arc::ptr_eq`로 ABA 안전 검증)로 전환했다.
  - **WP 8.2 (`flat_network_simplex.rs`, `network_simplex_layerer.rs`, `greedy_cycle_breaker.rs`)**: `Arc<Mutex<NNode>>`/`NEdge` 할당을 완전 제거한 평탄 SoA `FlatNetworkSimplex`(120개 무작위 그래프 비트 일치 단위 테스트)와 단일 패스 평탄 CSR `NetworkSimplexLayerer`·`GreedyCycleBreaker`를 도입했다.
  - **WP 8.3 (`spacings.rs`, `p4nodes/bk/*`)**: `Spacings`의 힙 벡터를 인라인 `8×8` 배열과 무잠금 `get_vertical_spacing_fast`로 전환하고, Brandes & Koepf 노드 배치 전체(`NeighborhoodInformation`·`BKAlignedLayout`·`BKAligner`·`BKCompactor`·`ThresholdStrategy`·`BKNodePlacer`)를 네이티브 평탄 SoA 아레나로 전환해 `ArenaSync::from_lgraph_geometry_only` 및 `HashSet`/`BTreeMap` 핫패스 오버헤드를 제거했다.
  - **WP 8.4 (`label_and_node_size_processor.rs`, `l_graph_adapters.rs`, `node_dimension_calculation.rs`)**: 단순 동/서 무레이블 포트 노드를 위한 직접 `LGraph` 크기·포트 배치 fast path(`process_nodes_fast_path`)를 추가했다(복합 노드·`COMPOUND_NODE`·정렬·오버행·`UniformPortSpacing`·Phase 3 `has_external_ports` 가드 100% 보존, 정렬 5종×오버행×높이 조합 단위 테스트).
  - **WP 8.5 (`p3order/*`)**: `RECIP_PLUS_ONE` LUT·`all_nodes_pure_ew_io` 호이스팅·단일 포트 fast path·단일 사이드 융합 지연 포트 분배(`live_ports_externally_written` 무효화 + `assert_eq!` 길이 검사), 1-indexed Fenwick Tree(BIT) 교차 계수, `barycenter_heuristic` 이미 정렬된 레이어 조기 탈출 및 캐시 친화 `(f64, u32)` 정렬을 적용했다.
  - **WP 8.6 (`hyper_edge_cycle_detector.rs`, `orthogonal_routing_generator.rs`)**: 12B 비트패킹 `SegmentDep`·32B `#[repr(C)] CycleNode`·`const TRACK_CRIT: bool` 특수화로 중복 `solve_marks`를 통합하고, 64B `ActiveSeg` 분기 제거 비교 및 `min_diff_buf`/`node_ports_buf` 버퍼 재사용을 적용했다.
  - **잠재 스플라인 수명·순환 결함 해소 (`spline_segment.rs`, `spline_edge_router.rs`, `final_spline_bendpoints_calculator.rs`, `elk_layered.rs`)**: `NetworkSimplexLayerer`가 과거 `component_nodes: Vec<LNodeRef>`를 해제하지 않아 우연히 가려졌던 `LabelDummyRemover` 이후 detached dummy port의 `Weak<LNode>` 만료 문제를 `SplineSegment::{source_port_owner, target_port_owner}`(계산 직후 해제)로 Java GC 도달성과 일치시켰다. 또한 `pro` 리뷰에서 포착된 `SPLINE_SURVIVING_EDGE` 자기순환 미해제를 수정하고 취소·언와인드 시 `SplineCleanupGuard`(정상 경로 비용 0)로 스플라인 `Arc` 순환을 완전 차단했다. `memory_allocations.rs`에는 `parking_lot_core` 전역 해시테이블 1회성 지연 할당(`1056B / 2 allocs`) 워밍업(`warm_parking_lot_hashtable`)을 추가했다.
- **교대 A/B 결과 (`38873c49` → Phase 8)**:
  - **실제 모델 1,447개 (`rust_api`, 3라운드 교대)**: 총합 **`1,255.353 → 1,105.352 ms` (-11.95%, 1.136×, `1,445/1,447` 개선)** (`InverseKinematics` -16.35%, `EPlusSimulation` -16.97%, `ActiveRearSteeringCT` -19.76%, `Trilateration` -12.26%, `Starmac` -12.78%, `PrintingPress` -12.09%).
  - **26 합성 시나리오 (`rust_native` 5라운드 교대)**: 평균 **`6.517 → 5.904 ms` (-9.41%, 1.10×)** (`layered_small` -29.55%, `layered_medium` -29.78%, `layered_large` -22.87% 5/5, `layered_xlarge` `67.643 → 59.303 ms` **-12.33% 5/5**, `routing_polyline` -38.70% 5/5, `routing_orthogonal` -35.58% 5/5, `routing_splines` -23.80% 5/5, `crossmin_layer_sweep` -31.69% 5/5, `crossmin_none` -43.11% 5/5, `hierarchy_flat` -24.13% 5/5, `hierarchy_nested` -36.44% 5/5).
  - **26 합성 시나리오 (`rust_api` 5라운드 교대, 25/26 개선, +5% 초과 0건)**: 평균 **`6.591 → 6.021 ms` (-8.65%, 1.09×)** (`layered_small` -28.60%, `layered_medium` -27.50%, `layered_large` -24.23% 5/5, `layered_xlarge` `68.777 → 60.410 ms` **-12.16% 5/5**, `routing_orthogonal` -34.22% 5/5, `crossmin_none` -41.59% 5/5, `hierarchy_nested` -38.01%).
  - **JS 모드별 7라운드 교대 A/B (Phase 7 번들 → Phase 8 번들, 26 합성)**:
    - `elk_napi` (`ELK.layout`): 평균 **`6.351 → 5.918 ms` (-6.82%, 1.07×)** — 전 11개 Layered 시나리오 압승 (`layered_small` -22.22% 7/7, `layered_medium` -24.55% 7/7, `layered_large` -25.45% 7/7, `layered_xlarge` `65.559 → 57.831 ms` -11.79% 7/7, `routing_orthogonal` -26.33% 7/7, `crossmin_none` -32.10% 7/7).
    - `elk_wasm` (`ELK.layout`): 평균 **`8.887 → 8.290 ms` (-6.72%, 1.07×)** — 전 11개 Layered 시나리오 **7/7 전승** (`layered_small` -23.80%, `layered_medium` -26.19%, `layered_large` -11.09%, `layered_xlarge` `88.211 → 77.686 ms` -11.93%, `routing_polyline` -28.24%, `routing_orthogonal` -24.72%, `crossmin_none` -27.43%, `hierarchy_nested` -29.46%).
    - `raw_napi` (`layout_json`): 평균 **`6.218 → 5.803 ms` (-6.68%, 1.07×)** (`layered_xlarge` `64.471 → 57.204 ms` -11.27% 7/7, `crossmin_none` -41.28% 7/7, `hierarchy_nested` -36.10% 7/7).
    - `raw_wasm` (`layout_json`): 평균 **`8.295 → 7.673 ms` (-7.50%, 1.08×)** (`layered_small` -26.51% 7/7, `layered_medium` -27.82% 7/7, `layered_large` -16.89%, `layered_xlarge` `83.130 → 73.739 ms` -11.30%, `routing_orthogonal` -33.44% 7/7, `crossmin_none` -38.89% 7/7, `hierarchy_nested` -31.38% 7/7).
- **검증**: `cargo build --workspace` / `cargo clippy --workspace --all-targets -- -D warnings` / WASM(기본·`+simd128`) 경고 0건; `cargo test --workspace` **1,222 passed / 0 failed / 2 ignored** (단위 테스트 6건 추가); Model parity **1,989/1,989** (`drift=0`, `skipped=9`, `errors=0`, `total_diffs=0`); Strict phase-step trace **1,997 정상(`byte_certified=1,996` + `directly_compared=1`) + 1 예상 예외, 196,407단계 일치** (`failed_models=0`); 전체 1,998모델 릴리스 `memory_allocations` 잔존 **0B·0건**(183.17s); Vitest **70/70** (WASM 정상 상태 60회 반복 메모리 증분 0B); 3-way JS parity(`--require-java`, `elkjs 0.12.2` + Java `0.12.2`) **NAPI · Web WASM · Node CJS WASM 각 550/550 Java 일치 (`PASS 547 + ELKJS_DRIFT 3`, failures 0)**; 독립 코드리뷰(`pro`) 2회전 CLEAN.

## Track B Phase 9: `ElkGraph` 경계·평탄 `ForsterConstraintResolver`·교차 알고리즘 최적화 및 최종 검증 (`0.13.0`, 2026-12-02)

- **측정 환경**: Mac mini `Macmini9,1`, Apple M1 (4P+4E), RAM 8 GB, macOS 27.2 (`26B123`), Rust 1.97.1 (`release`, `--features mimalloc-alloc` 및 fat LTO NAPI/WASM `+simd128` + `wasm-opt -O3`), Node `v24.22.1`. Phase 8(`0c98b420`) 및 기준선 `0.12.3`(`c7279b48`)·Phase 3 JS 번들(`d9ad1c31`) 대비 동일 머신 교대 A/B 측정.
- **주요 변경**:
  - **WP 9.1 (메타데이터 CoW·언박싱 옵션 파싱·사전 방문자 융합 — `org.eclipse.elk.core`, `org.eclipse.elk.alg.layered`, `org.eclipse.elk.graph.json`)**:
    - `LayoutAlgorithmData` 및 `LayoutOptionData`를 `Arc<Inner>` Copy-on-Write 래퍼로 전환(8B 인라인 `PropertyValue::InlineValue` 저장, 조회/복제 시 힙 할당 0건, setter는 `Arc::make_mut`).
    - `LayoutOptionData::parse_property_value`로 `Bool`/`Int`/`Float` 언박싱 직접 파싱을 제공하고, `core_options_meta.rs` 및 `layered_meta_data_provider.rs`에 등록 시 1회 사전 정규화된 열거형 변형 테이블과 64B 스택 `normalize_enum_token_stack`을 적용해 열거형 파싱당 힙 할당을 제거했다.
    - `StreamOptionSetter`·`BinaryOptionSetter`가 `Enum`/`EnumSet`까지 포함한 `Option<PropertyValue>`를 캐싱하도록 확장하고, 1-to-1 동일 부모 비루트 간선의 O(1) 컨테이너 부착 fast path를 추가했다.
    - `RecursiveGraphLayoutEngine`의 기본(`!validate_graph && !validate_options`) 경로에 무복제 융합 순회 `apply_default_pre_visitors`(중첩 `ElkLabel` 지원 포함)·`DeprecatedLayoutOptionReplacer::replace_in_props`·`LayoutAlgorithmResolver::visit_node`를 도입했다.
  - **WP 9.2 (Layered 경계 무복제·단일 잠금·직접 마진 계산 — `org.eclipse.elk.alg.layered`)**:
    - `LayeredLayoutProvider::layout` 및 `ElkGraphImporter::with_graph_properties`의 불필요한 `MapPropertyHolder::clone()`을 제거하고, `OriginStore::elements`를 밀집 `Vec<ElkGraphElementRef>`(O(1) 인덱싱)로 전환했다.
    - `ElkGraphLayoutTransferrer`에서 `lgraph`/`lnode`/`elk_node` 잠금·대여를 단일 블록으로 통합하고(`ns_default_flex` 그래프당 1회 캐싱, 단일 송신 간선 무할당 처리, `nested_graphs` 1패스 수집, `collect_nodes_from_graph` `FxHashSet` 사전 할당), `InnermostNodeMarginCalculator`를 `LGraphAdapters` 없이 `LGraph` 레이어 직접 순회로 교체했다(비트 일치 단위 테스트 추가).
  - **WP 9.3 (`ForsterConstraintResolver` 평탄화 및 `indexed_order` 전역 해금 — `org.eclipse.elk.alg.layered/p3order/*`)**:
    - `ForsterConstraintResolver`를 레이어별 정적 제약 캐시(`LayerConstraintCache` O(1) 조기 종료), 아레나 슬롯·스크래치 재사용(`FlatGroup` · `split_at_mut`, 무할당·무해시·무잠금), 역순 `.rev()` LIFO 선행 탐색, 제자리 순환 치환(`nodes`와 `indexed` 동시 스왑) 구조로 전면 재설계했다.
    - `GraphInfoHolder`의 `&& !bary.constraint_resolver.can_reorder()` 제한을 해제해 북/남 포트 및 레이아웃 유닛 제약이 있는 실제 Ptolemy 모델까지 전량 `indexed_order` 고속 교차 최소화 경로를 타도록 해금했다(`indexed_sweeps_with_forster_constraints_match_reference_order` 단위 테스트 추가).
  - **WP 9.4 (교차 알고리즘 경계 최적화 — `force`, `radial`, `rectpacking`)**:
    - `Force`: `ForceLayoutProvider` 불필요 속성 복제 제거, `ElkGraphImporter` 밀집 `Vec` 원점 테이블 + 노드당 5회→1회 대여 통합 + `FxHashMap`/`FxHashSet`, `ComponentsProcessor` `node_remap` 평탄 `Vec` 전환.
    - `Radial`: `RadialUtil` 언와인드·중첩 안전 RAII `SuccessorCacheGuard`(standalone `depth == 0` 누수 차단)로 `EadesRadial`의 후속자 캐시를 `RadiusExtensionOverlapRemoval`에 직접 전달해 중복 트리 순회를 제거했다.
    - `RectPacking`: 포트·레이블·간선이 없는 단순 사각형 집합의 크기가 패킹 중 변하지 않은 경우(`to_bits()` 일치) 중복 2차 `NodeMicroLayout` 호출을 생략했다.
- **교대 A/B 결과 (Phase 8 `0c98b420` → Phase 9)**:
  - **실제 모델 1,447개 (`rust_api`, 3라운드 교대)**: 총합 **`1,201.057 → 926.219 ms` (-22.88%, 1.297×, `1,379/1,447` 개선)** (재측정 **`1,395.436 → 1,058.998 ms` -24.11%, 1.318×**; `CounterMachine` -46.00%, `CounterMachineWithException` -42.55%, `Trilateration` -33.15%, `EPlusSimulation` -30.27%, `InverseKinematics` -28.48%, `PrintingPress` -26.24%).
  - **26 합성 시나리오 (`rust_native` 5라운드 교대, 22/26 개선, +5% 초과 0건)**: 평균 **`5.423 → 5.387 ms` (-0.68%; 합계 `141.009 → 140.051 ms`)** (`radial_xlarge` **-12.74%**, `radial_large` -10.73%, `hierarchy_nested` -8.60%, `layered_medium` -6.06% 5/5, `layered_small` -5.66% 5/5, `stress_medium` -5.56%, `crossmin_none` -5.25%, `rectpacking_xlarge` -3.41%, `layered_xlarge` `53.27 ms` 4/5 승).
  - **26 합성 시나리오 (`rust_api` 5라운드 교대)**: 평균 **`6.393 → 5.743 ms` (-10.16%, 1.11×; 합계 `166.216 → 149.321 ms`)** (`layered_xlarge` `55.14 ms`, `stress_xlarge` `39.54 ms`, `mrtree_xlarge` `1.499 ms`, `radial_xlarge` `1.021 ms`, `rectpacking_xlarge` `0.655 ms`).
  - **JS 7라운드 모드별 교대 (Phase 8 번들 → Phase 9 번들, 26 합성)**: `raw_napi` **`5.577 → 5.507 ms` (-1.26%, 25/26 개선, +5% 초과 0건)** (`radial_xlarge` -6.27% 7/7, `hierarchy_nested` -5.91% 6/7, `stress_medium` -5.25% 7/7, `rectpacking_xlarge` -3.99% 7/7), `raw_wasm` **`8.687 → 8.246 ms` (-5.08%)**, `elk_wasm` **`10.074 → 9.910 ms` (-1.63%)**. `.wasm` 크기 **`5.4 MB`**(Phase 8 `5.76 MB` 대비 -360 KB), `darwin-arm64` `.node` **`6.8 MB`**.
- **검증**: `cargo build --workspace` / `cargo clippy --workspace --all-targets -- -D warnings` / WASM(기본·`+simd128`) 경고 0건; `scripts/bump_version.py --check` = `0.13.0`; `cargo test --workspace` **1,224 passed / 0 failed / 2 ignored** (단위 테스트 2건 추가); Model parity **1,989/1,989** (`drift=0`, `skipped=9`, `errors=0`, `total_diffs=0`); Strict phase-step trace **1,997 정상(`byte_certified=1,996` + `directly_compared=1`) + 1 예상 예외, 196,407단계 일치** (`failed_models=0`); 전체 1,998모델 릴리스 `memory_allocations` 잔존 **0B·0건**(60.45s); recursive 60 ms 예산 **8/8 통과**(`box_sparse` 0.07 ms, `fixed_dense` 0.31 ms, 최대 0.71 ms); layered phase wiring parity 통과; Vitest **70/70** (WASM 정상 상태 60회 반복 메모리 증분 0B); 3-way JS parity(`--require-java`, `elkjs 0.12.2` + Java `0.12.2`) **NAPI · Web WASM · Node CJS WASM 각 550/550 Java 일치 (`PASS 547 + ELKJS_DRIFT 3`, failures 0)**; 독립 코드리뷰(`pro`) 2회전 CLEAN.

## 0.12.4 Track A~B 9단계 최종 누적 요약 (`c7279b48` → Phase 9 최종, `v0.12.4` 릴리스)

> **버전 동기화 참고**: Phase 6~9 개발 중 임시로 `0.13.0` 버전을 사용했으나, `VERSIONING.md` § 1의 ELK Java `MAJOR.MINOR` 정렬 원칙(현재 `external/elk` = `v0.12.2`)에 따라 최종 배포 버전을 **`0.12.4`** (`v0.12.4` on `releases/0.12.0`)로 확정·동기화했다.

동일 머신(Mac mini `Macmini9,1`, Apple M1 4P+4E, 8 GB RAM, macOS 27.2, Rust 1.97.1, `mimalloc-alloc`, Node `v24.22.1`) 정식 교대 A/B 기준:

| 지표 / 엔진 | 기준선 | Phase 9 최종 | 변화율 | 배수 | 개선 수 |
| --- | ---: | ---: | ---: | ---: | --- |
| **1,447 실제 모델 합계 (`rust_api`, 3R)** (`c7279b48` 대비) | 2,183.574 ms | **1,052.676 ms** | **-51.79%** | **2.07×** | 1,426 / 1,447 |
| **26 합성 평균 (`rust_native`, 5R)** (`c7279b48` 대비) | 7.691 ms | **5.889 ms** | **-23.43%** | **1.31×** | **26 / 26** |
| **26 합성 평균 (`rust_api`, 5R)** (`c7279b48` 대비) | 7.142 ms | **5.530 ms** | **-22.58%** | **1.29×** | **26 / 26** |
| **26 합성 평균 (`elk_napi`, 5R)** (Phase 3 `dist_p3` 대비) | 7.237 ms | **5.715 ms** | **-21.03%** | **1.27×** | **26 / 26** |
| **26 합성 평균 (`raw_napi`, 5R)** (Phase 3 `dist_p3` 대비) | 6.447 ms | **5.507 ms** | **-14.58%** | **1.17×** | **26 / 26** |
| **26 합성 평균 (`elk_wasm`, 5R)** (Phase 3 `dist_p3` 대비) | 12.125 ms | **9.477 ms** | **-21.84%** | **1.28×** | 24 / 26 |
| **26 합성 평균 (`raw_wasm`, 5R)** (Phase 3 `dist_p3` 대비) | 13.769 ms | **11.136 ms** | **-19.12%** | **1.24×** | 22 / 26 |

- 대형 합성 6대 시나리오 (`rust_api`, `c7279b48` → Phase 9 최종): `layered_xlarge` **`71.202 → 54.155 ms` (-23.94%, 1.31× 5/5)**, `stress_xlarge` **`46.664 → 38.973 ms` (-16.48%, 1.20×)**, `force_xlarge` **`31.174 → 28.788 ms` (-7.65%, 1.08× 5/5)**, `rectpacking_xlarge` **`2.580 → 0.636 ms` (-75.34%, 4.06× 5/5)**, `mrtree_xlarge` **`4.020 → 1.508 ms` (-62.50%, 2.67× 5/5)**, `radial_xlarge` **`2.406 → 1.015 ms` (-57.82%, 2.37× 5/5)**.
- 대표 Ptolemy 실제 모델 (`rust_api`, `c7279b48` → Phase 9 최종): `InverseKinematics.json` **`38.491 → 10.551 ms` (-72.59%, 3.65×)**, `PrintingPress-Validation` **`26.812 → 7.419 ms` (-72.33%, 3.61×)**, `Trilateration`(hier) **`39.564 → 11.178 ms` (-71.75%, 3.54×)**, `CounterMachineWithException` **`23.865 → 6.933 ms` (-70.95%, 3.44×)**, `Starmac` **`24.453 → 7.175 ms` (-70.66%, 3.41×)**, `EPlusSimulation` **`28.031 → 8.227 ms` (-70.65%, 3.41×)**.
- 모든 단일 그래프 알고리즘은 엄격한 단일 스레드 제약을 유지했으며, 공개 JSON API · `elk-layout` facade · `@openedges/elk-layout` npm API 100% 호환성과 Java parity(`1,989/1,989` · `196,407`단계 · 3-way JS 각 `550/550` · 메모리 잔존 0B)를 전 단계 무손실 보존했다.

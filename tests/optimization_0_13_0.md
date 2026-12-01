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

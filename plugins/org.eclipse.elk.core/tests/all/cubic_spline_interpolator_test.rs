use org_eclipse_elk_core::org::eclipse::elk::core::math::{
    BezierSpline, CubicSplineInterpolator, ISplineInterpolator, KVector,
};

#[test]
fn calculate_closed_bezier_spline_test() {
    let v0 = KVector::with_values(5.0, 50.0);
    let v1 = KVector::with_values(10.0, 70.0);
    let v2 = KVector::with_values(30.0, 100.0);
    let v3 = KVector::with_values(60.0, 70.0);
    let v4 = KVector::with_values(70.0, 40.0);
    let vectors = [v0, v1, v2, v3, v4];
    let spline = CubicSplineInterpolator.calculate_closed_bezier_spline(&vectors);
    assert_eq!(v0, spline.get_end_point());

    let v0 = KVector::with_values(5.0, 50.0);
    let v1 = KVector::with_values(10.0, 50.0);
    let v2 = KVector::with_values(30.0, 50.0);
    let v3 = KVector::with_values(60.0, 50.0);
    let v4 = KVector::with_values(70.0, 50.0);
    let vectors_h = [v0, v1, v2, v3, v4];
    let spline = CubicSplineInterpolator.calculate_closed_bezier_spline(&vectors_h);
    assert!((spline.get_start_point().y - 50.0).abs() < 1e-9);
    assert!((spline.get_end_point().y - 50.0).abs() < 1e-9);
    for v in spline.get_inner_points() {
        assert!((v.y - 50.0).abs() < 1e-9);
    }

    let v0 = KVector::with_values(100.0, 10.0);
    let v1 = KVector::with_values(100.0, 50.0);
    let v2 = KVector::with_values(100.0, 100.0);
    let v3 = KVector::with_values(100.0, 120.0);
    let v4 = KVector::with_values(100.0, 200.0);
    let vectors_v = [v0, v1, v2, v3, v4];
    let spline = CubicSplineInterpolator.calculate_closed_bezier_spline(&vectors_v);
    assert!((spline.get_start_point().x - 100.0).abs() < 1e-9);
    assert!((spline.get_end_point().x - 100.0).abs() < 1e-9);
    for v in spline.get_inner_points() {
        assert!((v.x - 100.0).abs() < 1e-9);
    }
}

fn curve_bits(spline: &BezierSpline) -> String {
    let point = |vector: &KVector| format!("{:x},{:x}", vector.x.to_bits(), vector.y.to_bits());
    spline
        .get_curves()
        .iter()
        .map(|curve| {
            format!(
                "[{} {} {} {}]",
                point(&curve.start),
                point(&curve.first_control),
                point(&curve.second_control),
                point(&curve.end)
            )
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Java adds a control vector to a point with `KVector.sum`, which starts from `(0, 0)`:
/// `-0.0` plus `-0.0` gives `+0.0` there. The expected bits are the output of ELK Java
/// `0.12.2` for the same points.
#[test]
fn control_points_have_the_signed_zeros_of_java() {
    let open = CubicSplineInterpolator.interpolate_points(&[
        KVector::with_values(-0.0, 0.001),
        KVector::with_values(-1.58e189, -5.0),
    ]);
    assert_eq!(
        curve_bits(&open),
        "[8000000000000000,3f50624dd2f1a9fc 0,3f50624dd2f1a9fc \
         e736b20c6aafae74,c014000000000000 e736b20c6aafae74,c014000000000000]"
    );

    let open = CubicSplineInterpolator.interpolate_points(&[
        KVector::with_values(-0.0, -0.0),
        KVector::with_values(-0.0, 5.0),
        KVector::with_values(-0.0, 10.0),
    ]);
    assert_eq!(
        curve_bits(&open),
        "[8000000000000000,8000000000000000 0,3ff0000000000000 \
         8000000000000000,4004000000000000 8000000000000000,4014000000000000] \
         [8000000000000000,4014000000000000 0,401e000000000000 \
         8000000000000000,4026000000000000 8000000000000000,4024000000000000]"
    );

    let closed = CubicSplineInterpolator.calculate_closed_bezier_spline(&[
        KVector::with_values(-0.0, -0.0),
        KVector::with_values(-0.0, 5.0),
        KVector::with_values(3.0, -0.0),
        KVector::with_values(-0.0, -0.0),
    ]);
    assert_eq!(
        curve_bits(&closed),
        "[8000000000000000,8000000000000000 0,3ffaa9fbe76c8b43 \
         bfefff2e48e8a71e,4014000000000000 8000000000000000,4014000000000000] \
         [8000000000000000,4014000000000000 3fefff2e48e8a71e,4014000000000000 \
         4008000000000000,3ffaa9fbe76c8b43 4008000000000000,8000000000000000] \
         [4008000000000000,8000000000000000 4008000000000000,bffaa9fbe76c8b43 \
         3fefff2e48e8a71e,8000000000000000 8000000000000000,8000000000000000] \
         [8000000000000000,8000000000000000 bfefff2e48e8a71e,0 \
         8000000000000000,bffaa9fbe76c8b43 8000000000000000,8000000000000000]"
    );
}

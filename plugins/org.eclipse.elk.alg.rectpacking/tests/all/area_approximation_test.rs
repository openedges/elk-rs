use org_eclipse_elk_alg_rectpacking::org::eclipse::elk::alg::rectpacking::options::OptimizationGoal;
use org_eclipse_elk_alg_rectpacking::org::eclipse::elk::alg::rectpacking::p1widthapproximation::AreaApproximation;
use org_eclipse_elk_core::org::eclipse::elk::core::math::ElkPadding;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ElkGraphUtil;

#[test]
fn repeated_rectangle_uses_live_borders() {
    let rectangle = |width, height| {
        let node = ElkGraphUtil::create_node(None);
        node.borrow_mut()
            .connectable()
            .shape()
            .set_dimensions(width, height);
        node
    };
    let first = rectangle(1.0, 20.0);
    let repeated = rectangle(20.0, 20.0);
    let last = rectangle(30.0, 1.0);
    let rectangles = [
        first.clone(),
        repeated.clone(),
        repeated.clone(),
        last.clone(),
    ];

    let approximation = AreaApproximation::new(1.3, OptimizationGoal::AspectRatioDriven, true);
    let drawing = approximation.approx_bounding_box(&rectangles, 11.0, &ElkPadding::default());

    // The repeated square moves from (12, 0) to (0, 31). Its old right
    // border would place the last rectangle at (31, 31).
    assert_eq!(
        (drawing.drawing_width(), drawing.drawing_height()),
        (61.0, 51.0)
    );
    assert_eq!(
        (drawing.next_x_coordinate(), drawing.next_y_coordinate()),
        (31.0, 0.0)
    );
    for (node, expected) in [
        (first, (0.0, 0.0)),
        (repeated, (0.0, 31.0)),
        (last, (31.0, 0.0)),
    ] {
        let mut node = node.borrow_mut();
        let shape = node.connectable().shape();
        assert_eq!((shape.x(), shape.y()), expected);
    }
}

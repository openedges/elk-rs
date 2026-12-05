use std::cell::RefCell;
use std::rc::Rc;

use serde_json::Value;

use org_eclipse_elk_core::org::eclipse::elk::core::util::{BasicProgressMonitor, Maybe};
use org_eclipse_elk_core::org::eclipse::elk::core::{
    IGraphLayoutEngine, RecursiveGraphLayoutEngine,
};
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ElkGraphUtil;
use org_eclipse_elk_graph::org::eclipse::elk::graph::{ElkConnectableShapeRef, ElkEdgeSection};
use org_eclipse_elk_graph_json::org::eclipse::elk::graph::json::layout_api::{
    ensure_initialized, layout_json,
};
use org_eclipse_elk_graph_json::org::eclipse::elk::graph::json::ElkGraphJson;

use super::common::*;

#[test]
fn edge_section_import() {
    let graph = r#"
    {
      "id": "root",
      "properties": {
        "direction": "DOWN"
      },
      "children": [{"id": "n1"}, {"id": "n2"}],
      "edges": [{"id": "e1",
        "sources": [ "n1" ],
        "targets": [ "n2" ],
        "sections": [{
            "id": "s1",
            "startPoint": {"x": 1, "y": 1},
            "endPoint": {"x": 2, "y": 2},
            "incomingShape": "n1",
            "outgoingSections": [ 44 ]
        },{
            "id": 44,
            "startPoint": {"x": 3, "y": 3},
            "endPoint": {"x": 4, "y": 4},
            "incomingSections": [ "s1" ],
            "outgoingShape": "n2"
        }]
      }]
    }
    "#;

    let root = ElkGraphJson::for_graph(graph).to_elk().unwrap();
    assert_eq!(node_children(&root).len(), 2);
    let children = node_children(&root);
    let n1 = find_node(&children, "n1");
    let n2 = find_node(&children, "n2");

    let edge = node_edges(&root).remove(0);
    let sections = edge_sections(&edge);
    assert_eq!(sections.len(), 2);

    let s1 = find_section(&sections, "s1");
    let s44 = find_section(&sections, "44");

    let incoming = s1.borrow().incoming_shape().unwrap();
    let outgoing = s44.borrow().outgoing_shape().unwrap();
    assert!(incoming.ptr_eq(&ElkConnectableShapeRef::Node(n1)));
    assert!(outgoing.ptr_eq(&ElkConnectableShapeRef::Node(n2)));

    let s1_out = s1.borrow().outgoing_sections();
    assert_eq!(s1_out.len(), 1);
    assert!(Rc::ptr_eq(&s1_out[0], &s44));

    let s44_in = s44.borrow().incoming_sections();
    assert_eq!(s44_in.len(), 1);
    assert!(Rc::ptr_eq(&s44_in[0], &s1));
}

#[test]
fn preserve_section_ids() {
    let graph = r#"
    {
      id: "root",
      properties: {
        'elk.algorithm': 'random'
      },
      children: [
        { id: "n1", width: 10, height: 10 },
        { id: "n2", width: 10, height: 10 }
      ],
      edges: [{
        id: "e1", sources: [ "n1" ], targets: [ "n2" ],
        sections: [{
          id: "xyz",
          startPoint: { x: 0, y: 0 },
          bendPoints: [{ x: 20, y: 0 }],
          endPoint: { x: 50, y: 0 }
        }]
      }]
    }"#;

    let shared = Rc::new(RefCell::new(parse_lenient_json(graph)));
    let mut importer = Maybe::default();
    let root = ElkGraphJson::for_graph_shared(shared.clone())
        .remember_importer(&mut importer)
        .to_elk()
        .unwrap();

    let edge = node_edges(&root).remove(0);
    let section = find_section(&edge_sections(&edge), "xyz");
    assert!(section.borrow().identifier().is_some());

    let mut engine = RecursiveGraphLayoutEngine::new();
    engine.layout(&root, &mut BasicProgressMonitor::new());

    importer
        .get_mut()
        .expect("importer")
        .transfer_layout(&root)
        .unwrap();

    let serialized = serde_json::to_string(&*shared.borrow()).unwrap();
    assert!(serialized.contains("\"id\":\"xyz\""));
}

#[test]
fn do_not_add_empty_sections_array_extended_edge() {
    let graph = r#"
    {
      id: "root",
      children: [
        { id: "n1", width: 10, height: 10 },
        { id: "n2", width: 10, height: 10 }
      ],
      edges: [{ id: "e1", sources: [ "n1" ], targets: [ "n2" ] }]
    }"#;

    let s = to_json_graph_and_back(graph);
    assert!(!s.contains("\"sections\""));
}

#[test]
fn do_not_add_empty_sections_array_primitive_edge() {
    let graph = r#"
    {
      id: "root",
      children: [
        { id: "n1", width: 10, height: 10 },
        { id: "n2", width: 10, height: 10 }
      ],
      edges: [{ id: "e1", source: "n1", target: "n2" }]
    }"#;

    let s = to_json_graph_and_back(graph);
    assert!(!s.contains("\"sections\""));
}

#[test]
fn section_outgoing_link_populates_opposite_incoming_section_on_import_and_layout() {
    ensure_initialized();
    // Exact reproducer from openedges/elk-lean#4 item 3
    let graph = r#"{
        "id": "g",
        "layoutOptions": { "algorithm": "box" },
        "children": [{ "id": "a", "width": 10, "height": 10 }],
        "edges": [{
            "id": "e",
            "sources": ["a"],
            "targets": ["a"],
            "sections": [
                {
                    "id": "s",
                    "startPoint": { "x": 1, "y": 2 },
                    "endPoint": { "x": 3, "y": 4 },
                    "outgoingSections": ["t"]
                },
                {
                    "id": "t",
                    "startPoint": { "x": 3, "y": 4 },
                    "endPoint": { "x": 5, "y": 6 }
                }
            ]
        }]
    }"#;

    // 1. Direct import model check
    let root = ElkGraphJson::for_graph(graph).to_elk().unwrap();
    let edge = node_edges(&root).remove(0);
    let sections = edge_sections(&edge);
    let s = find_section(&sections, "s");
    let t = find_section(&sections, "t");
    assert_eq!(s.borrow().outgoing_sections().len(), 1);
    assert!(Rc::ptr_eq(&s.borrow().outgoing_sections()[0], &t));
    assert_eq!(t.borrow().incoming_sections().len(), 1);
    assert!(Rc::ptr_eq(&t.borrow().incoming_sections()[0], &s));

    // 2. Layout + transferLayout via both DOM and layout_json
    let shared = Rc::new(RefCell::new(parse_lenient_json(graph)));
    let mut importer = Maybe::default();
    let dom_root = ElkGraphJson::for_graph_shared(shared.clone())
        .remember_importer(&mut importer)
        .to_elk()
        .unwrap();
    let mut engine = RecursiveGraphLayoutEngine::new();
    engine.layout(&dom_root, &mut BasicProgressMonitor::new());
    importer
        .get_mut()
        .expect("importer")
        .transfer_layout(&dom_root)
        .unwrap();
    let dom_out = shared.borrow().clone();
    let json_out: Value = serde_json::from_str(&layout_json(graph, "{}").unwrap()).unwrap();

    for out in [dom_out, json_out] {
        let secs = out["edges"][0]["sections"].as_array().expect("sections");
        assert_eq!(secs.len(), 2);
        assert_eq!(secs[0]["id"], "s");
        assert_eq!(secs[0]["outgoingSections"], serde_json::json!(["t"]));
        assert!(secs[0].get("incomingSections").is_none());
        assert_eq!(secs[1]["id"], "t");
        assert_eq!(secs[1]["incomingSections"], serde_json::json!(["s"]));
        assert!(secs[1].get("outgoingSections").is_none());
    }
}

#[test]
fn section_links_maintain_opposites_without_duplicates_and_allow_self_link() {
    ensure_initialized();
    let graph = r#"{
        "id": "g",
        "children": [{ "id": "a", "width": 10, "height": 10 }],
        "edges": [{
            "id": "e",
            "sources": ["a"],
            "targets": ["a"],
            "sections": [
                {
                    "id": "u",
                    "startPoint": { "x": 0, "y": 0 },
                    "endPoint": { "x": 1, "y": 1 }
                },
                {
                    "id": "s",
                    "startPoint": { "x": 1, "y": 2 },
                    "endPoint": { "x": 3, "y": 4 },
                    "outgoingSections": ["t", "t"]
                },
                {
                    "id": "t",
                    "startPoint": { "x": 3, "y": 4 },
                    "endPoint": { "x": 5, "y": 6 },
                    "incomingSections": ["u", "s"]
                }
            ]
        }]
    }"#;

    let root = ElkGraphJson::for_graph(graph).to_elk().unwrap();
    let edge = node_edges(&root).remove(0);
    let sections = edge_sections(&edge);
    let u = find_section(&sections, "u");
    let s = find_section(&sections, "s");
    let t = find_section(&sections, "t");

    // u got opposite outgoing link to t
    let u_out = u.borrow().outgoing_sections();
    assert_eq!(u_out.len(), 1);
    assert!(Rc::ptr_eq(&u_out[0], &t));

    // s has deduplicated outgoing link to t
    let s_out = s.borrow().outgoing_sections();
    assert_eq!(s_out.len(), 1);
    assert!(Rc::ptr_eq(&s_out[0], &t));

    // t preserves [u, s] without duplicating s
    let t_in = t.borrow().incoming_sections();
    assert_eq!(t_in.len(), 2);
    assert!(Rc::ptr_eq(&t_in[0], &u));
    assert!(Rc::ptr_eq(&t_in[1], &s));

    // Self-link must not double-borrow panic
    let self_sec = ElkEdgeSection::new();
    ElkEdgeSection::add_outgoing_section(&self_sec, &self_sec);
    ElkEdgeSection::add_incoming_section(&self_sec, &self_sec);
    assert_eq!(self_sec.borrow().outgoing_sections().len(), 1);
    assert_eq!(self_sec.borrow().incoming_sections().len(), 1);

    // Missing referenced section ID returns an import error
    let bad_graph = r#"{
        "id": "g",
        "children": [{ "id": "a", "width": 10, "height": 10 }],
        "edges": [{
            "id": "e",
            "sources": ["a"],
            "targets": ["a"],
            "sections": [{
                "id": "s",
                "startPoint": { "x": 1, "y": 2 },
                "endPoint": { "x": 3, "y": 4 },
                "outgoingSections": ["missing"]
            }]
        }]
    }"#;
    assert!(ElkGraphJson::for_graph(bad_graph).to_elk().is_err());
}

#[test]
fn export_preserves_forward_section_links_and_section_numbering() {
    ensure_initialized();

    // 1. Named forward link [s -> t] exported via ElkGraphJson::for_elk
    let graph = r#"{
        "id": "g",
        "children": [{ "id": "a", "width": 10, "height": 10 }],
        "edges": [{
            "id": "e",
            "sources": ["a"],
            "targets": ["a"],
            "sections": [
                {
                    "id": "s",
                    "startPoint": { "x": 1, "y": 2 },
                    "endPoint": { "x": 3, "y": 4 },
                    "outgoingSections": ["t"]
                },
                {
                    "id": "t",
                    "startPoint": { "x": 3, "y": 4 },
                    "endPoint": { "x": 5, "y": 6 }
                }
            ]
        }]
    }"#;
    let imported = ElkGraphJson::for_graph(graph).to_elk().unwrap();
    let exported: Value =
        serde_json::from_str(&ElkGraphJson::for_elk(imported).to_json()).unwrap();
    let secs = exported["edges"][0]["sections"]
        .as_array()
        .expect("exported named sections");
    assert_eq!(secs.len(), 2);
    assert_eq!(secs[0]["id"], "s");
    assert_eq!(secs[0]["outgoingSections"], serde_json::json!(["t"]));
    assert!(secs[0].get("incomingSections").is_none());
    assert_eq!(secs[1]["id"], "t");
    assert_eq!(secs[1]["incomingSections"], serde_json::json!(["s"]));
    assert!(secs[1].get("outgoingSections").is_none());

    // 2. Unnamed sections preserve s0, s1 numbering order with forward links
    let root = ElkGraphUtil::create_graph();
    let n1 = ElkGraphUtil::create_node(Some(root.clone()));
    let n2 = ElkGraphUtil::create_node(Some(root.clone()));
    let edge = ElkGraphUtil::create_simple_edge(
        ElkConnectableShapeRef::Node(n1),
        ElkConnectableShapeRef::Node(n2),
    );
    let s0 = ElkEdgeSection::new();
    ElkEdgeSection::set_parent(&s0, Some(edge.clone()));
    let s1 = ElkEdgeSection::new();
    ElkEdgeSection::set_parent(&s1, Some(edge.clone()));
    ElkEdgeSection::add_outgoing_section(&s0, &s1);

    let anon_exported: Value =
        serde_json::from_str(&ElkGraphJson::for_elk(root).to_json()).unwrap();
    let anon_secs = anon_exported["edges"][0]["sections"]
        .as_array()
        .expect("exported anonymous sections");
    assert_eq!(anon_secs.len(), 2);
    assert_eq!(anon_secs[0]["id"], "s0");
    assert_eq!(anon_secs[0]["outgoingSections"], serde_json::json!(["s1"]));
    assert_eq!(anon_secs[1]["id"], "s1");
    assert_eq!(anon_secs[1]["incomingSections"], serde_json::json!(["s0"]));
}

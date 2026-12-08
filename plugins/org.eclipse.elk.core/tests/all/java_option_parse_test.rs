//! Option values in strings, parsed like ELK Java `0.12.2` (`LayoutOptionData.parseValue`).
//!
//! The expected results are the output of unmodified ELK Java `0.12.2` for the same strings:
//! `null` where Java gives no value, otherwise the value with every `double` as the bits of
//! `Double.doubleToRawLongBits` in hexadecimal. The strings cover Java's `String.trim`, which
//! removes the control characters but not a no-break space, `String.split`, which drops
//! empty parts at the end, `Double.parseDouble` (type suffixes, hexadecimal, `Infinity`,
//! rounding), `Integer.parseInt` (digits of other scripts), `Boolean` with
//! `equalsIgnoreCase`, and the names and ordinals of enumeration constants.

use std::any::Any;
use std::sync::Arc;

use org_eclipse_elk_core::org::eclipse::elk::core::data::LayoutMetaDataService;
use org_eclipse_elk_core::org::eclipse::elk::core::math::{ElkPadding, KVector, KVectorChain};
use org_eclipse_elk_core::org::eclipse::elk::core::options::{Direction, SizeConstraint};
use org_eclipse_elk_core::org::eclipse::elk::core::util::EnumSet;

/// The option, the string, and the result of ELK Java.
const CASES: &[(&str, &str, &str)] = &[
    (
        "org.eclipse.elk.spacing.nodeNode",
        "1d",
        "f64:3ff0000000000000",
    ),
    (
        "org.eclipse.elk.spacing.nodeNode",
        "1F",
        "f64:3ff0000000000000",
    ),
    (
        "org.eclipse.elk.spacing.nodeNode",
        "0x1p4",
        "f64:4030000000000000",
    ),
    (
        "org.eclipse.elk.spacing.nodeNode",
        "0x1.8p1",
        "f64:4008000000000000",
    ),
    (
        "org.eclipse.elk.spacing.nodeNode",
        "0X.8P1d",
        "f64:3ff0000000000000",
    ),
    (
        "org.eclipse.elk.spacing.nodeNode",
        " 2.5 ",
        "f64:4004000000000000",
    ),
    (
        "org.eclipse.elk.spacing.nodeNode",
        "\u{1}2.5\u{1}",
        "f64:4004000000000000",
    ),
    ("org.eclipse.elk.spacing.nodeNode", "\u{a0}2.5", "null"),
    (
        "org.eclipse.elk.spacing.nodeNode",
        "Infinity",
        "f64:7ff0000000000000",
    ),
    (
        "org.eclipse.elk.spacing.nodeNode",
        "-Infinity",
        "f64:fff0000000000000",
    ),
    (
        "org.eclipse.elk.spacing.nodeNode",
        "+Infinity",
        "f64:7ff0000000000000",
    ),
    (
        "org.eclipse.elk.spacing.nodeNode",
        "NaN",
        "f64:7ff8000000000000",
    ),
    ("org.eclipse.elk.spacing.nodeNode", "inf", "null"),
    ("org.eclipse.elk.spacing.nodeNode", "nan", "null"),
    (
        "org.eclipse.elk.spacing.nodeNode",
        "1e400",
        "f64:7ff0000000000000",
    ),
    (
        "org.eclipse.elk.spacing.nodeNode",
        "1.",
        "f64:3ff0000000000000",
    ),
    (
        "org.eclipse.elk.spacing.nodeNode",
        ".5",
        "f64:3fe0000000000000",
    ),
    ("org.eclipse.elk.spacing.nodeNode", "1e", "null"),
    ("org.eclipse.elk.spacing.nodeNode", "\u{663}", "null"),
    (
        "org.eclipse.elk.spacing.nodeNode",
        "+.5e1D",
        "f64:4014000000000000",
    ),
    ("org.eclipse.elk.spacing.nodeNode", "1_0", "null"),
    (
        "org.eclipse.elk.spacing.nodeNode",
        "0x1.fffffffffffff8p0",
        "f64:4000000000000000",
    ),
    (
        "org.eclipse.elk.spacing.nodeNode",
        "0x1.fffffffffffff7ffp0",
        "f64:3fffffffffffffff",
    ),
    (
        "org.eclipse.elk.spacing.nodeNode",
        "2.4703282292062328e-324",
        "f64:1",
    ),
    (
        "org.eclipse.elk.spacing.nodeNode",
        "2.4703282292062327e-324",
        "f64:0",
    ),
    ("org.eclipse.elk.spacing.nodeNode", "1e-400", "f64:0"),
    (
        "org.eclipse.elk.spacing.nodeNode",
        "-0",
        "f64:8000000000000000",
    ),
    ("org.eclipse.elk.spacing.nodeNode", "0x", "null"),
    ("org.eclipse.elk.spacing.nodeNode", "0xp1", "null"),
    ("org.eclipse.elk.spacing.nodeNode", "1e+", "null"),
    (
        "org.eclipse.elk.spacing.nodeNode",
        "1e5f",
        "f64:40f86a0000000000",
    ),
    ("org.eclipse.elk.spacing.nodeNode", "1ee5", "null"),
    ("org.eclipse.elk.priority", "12", "Integer:12"),
    ("org.eclipse.elk.priority", "+12", "Integer:12"),
    ("org.eclipse.elk.priority", "-0", "Integer:0"),
    ("org.eclipse.elk.priority", "\u{663}", "Integer:3"),
    ("org.eclipse.elk.priority", "\u{ff13}", "Integer:3"),
    ("org.eclipse.elk.priority", "\u{661}\u{662}", "Integer:12"),
    ("org.eclipse.elk.priority", "2147483648", "null"),
    (
        "org.eclipse.elk.priority",
        "-2147483648",
        "Integer:-2147483648",
    ),
    (
        "org.eclipse.elk.priority",
        "2147483647",
        "Integer:2147483647",
    ),
    ("org.eclipse.elk.priority", " 1", "null"),
    ("org.eclipse.elk.priority", "1 ", "null"),
    ("org.eclipse.elk.priority", "1_0", "null"),
    ("org.eclipse.elk.priority", "+", "null"),
    ("org.eclipse.elk.priority", "-", "null"),
    ("org.eclipse.elk.priority", "00012", "Integer:12"),
    ("org.eclipse.elk.priority", "1.0", "null"),
    ("org.eclipse.elk.priority", "\u{967}\u{966}", "Integer:10"),
    ("org.eclipse.elk.noLayout", "true", "Boolean:true"),
    ("org.eclipse.elk.noLayout", "TRUE", "Boolean:true"),
    ("org.eclipse.elk.noLayout", "tRuE", "Boolean:true"),
    ("org.eclipse.elk.noLayout", "false", "Boolean:false"),
    ("org.eclipse.elk.noLayout", "FALSE", "Boolean:false"),
    ("org.eclipse.elk.noLayout", "fal\u{17f}e", "Boolean:false"),
    ("org.eclipse.elk.noLayout", "FAL\u{17f}e", "Boolean:false"),
    ("org.eclipse.elk.noLayout", " true", "null"),
    ("org.eclipse.elk.noLayout", "truee", "null"),
    ("org.eclipse.elk.noLayout", "yes", "null"),
    ("org.eclipse.elk.noLayout", "1", "null"),
    ("org.eclipse.elk.direction", "DOWN", "enum:DOWN"),
    ("org.eclipse.elk.direction", "down", "null"),
    ("org.eclipse.elk.direction", "Down", "null"),
    ("org.eclipse.elk.direction", "3", "enum:DOWN"),
    ("org.eclipse.elk.direction", "+3", "enum:DOWN"),
    ("org.eclipse.elk.direction", "\u{663}", "enum:DOWN"),
    ("org.eclipse.elk.direction", "\u{ff13}", "enum:DOWN"),
    ("org.eclipse.elk.direction", "5", "null"),
    ("org.eclipse.elk.direction", "-1", "null"),
    ("org.eclipse.elk.direction", " DOWN", "null"),
    ("org.eclipse.elk.direction", "DOWN ", "null"),
    ("org.eclipse.elk.direction", "03", "enum:DOWN"),
    ("org.eclipse.elk.direction", "\u{a0}3", "null"),
    ("org.eclipse.elk.nodeSize.constraints", "PORTS", "set:PORTS"),
    ("org.eclipse.elk.nodeSize.constraints", "ports", "null"),
    (
        "org.eclipse.elk.nodeSize.constraints",
        "[PORTS, NODE_LABELS]",
        "set:PORTS NODE_LABELS",
    ),
    (
        "org.eclipse.elk.nodeSize.constraints",
        "[PORTS,\u{1}NODE_LABELS]",
        "null",
    ),
    (
        "org.eclipse.elk.nodeSize.constraints",
        "PORTS\u{a0}NODE_LABELS",
        "null",
    ),
    ("org.eclipse.elk.nodeSize.constraints", "[]", "set:"),
    ("org.eclipse.elk.nodeSize.constraints", "[ ]", "set:"),
    (
        "org.eclipse.elk.nodeSize.constraints",
        "0 2",
        "set:PORTS NODE_LABELS",
    ),
    (
        "org.eclipse.elk.nodeSize.constraints",
        "[0,\u{663}]",
        "set:PORTS MINIMUM_SIZE",
    ),
    (
        "org.eclipse.elk.nodeSize.constraints",
        "PORTS,,MINIMUM_SIZE",
        "set:PORTS MINIMUM_SIZE",
    ),
    (
        "org.eclipse.elk.nodeSize.constraints",
        "PORTS;MINIMUM_SIZE",
        "null",
    ),
    ("org.eclipse.elk.nodeSize.constraints", "[PORTS]x", "null"),
    (
        "org.eclipse.elk.position",
        "(1,2)",
        "vec:3ff0000000000000,4000000000000000",
    ),
    (
        "org.eclipse.elk.position",
        "(1,2,)",
        "vec:3ff0000000000000,4000000000000000",
    ),
    (
        "org.eclipse.elk.position",
        "1, 2",
        "vec:3ff0000000000000,4000000000000000",
    ),
    ("org.eclipse.elk.position", "1,\u{a0}2", "null"),
    (
        "org.eclipse.elk.position",
        "(1;2)",
        "vec:3ff0000000000000,4000000000000000",
    ),
    (
        "org.eclipse.elk.position",
        "{1,2}",
        "vec:3ff0000000000000,4000000000000000",
    ),
    (
        "org.eclipse.elk.position",
        "[1,2]",
        "vec:3ff0000000000000,4000000000000000",
    ),
    (
        "org.eclipse.elk.position",
        "((1,2))",
        "vec:3ff0000000000000,4000000000000000",
    ),
    ("org.eclipse.elk.position", "1,2,3", "null"),
    ("org.eclipse.elk.position", "(1)", "null"),
    (
        "org.eclipse.elk.position",
        "( 1d , 0x1p1 )",
        "vec:3ff0000000000000,4000000000000000",
    ),
    (
        "org.eclipse.elk.position",
        "(\u{1}1,2\u{1})",
        "vec:3ff0000000000000,4000000000000000",
    ),
    (
        "org.eclipse.elk.position",
        "1\u{d}2",
        "vec:3ff0000000000000,4000000000000000",
    ),
    (
        "org.eclipse.elk.position",
        "1\u{a}2",
        "vec:3ff0000000000000,4000000000000000",
    ),
    ("org.eclipse.elk.position", ",1,2", "null"),
    (
        "org.eclipse.elk.bendPoints",
        "(1,2; 3,4)",
        "chain:3ff0000000000000,4000000000000000 4008000000000000,4010000000000000",
    ),
    (
        "org.eclipse.elk.bendPoints",
        "(1,2),(3,4)",
        "chain:3ff0000000000000,4000000000000000 4008000000000000,4010000000000000",
    ),
    (
        "org.eclipse.elk.bendPoints",
        "1 2 3 4",
        "chain:3ff0000000000000,4000000000000000 4008000000000000,4010000000000000",
    ),
    (
        "org.eclipse.elk.bendPoints",
        "1,2,3",
        "chain:3ff0000000000000,4000000000000000",
    ),
    ("org.eclipse.elk.bendPoints", "1\u{a0}2", "null"),
    ("org.eclipse.elk.bendPoints", "1\u{9}2\u{a}3\u{b}4", "null"),
    (
        "org.eclipse.elk.bendPoints",
        "(1,2)\u{c}(3,4)",
        "chain:3ff0000000000000,4000000000000000 4008000000000000,4010000000000000",
    ),
    ("org.eclipse.elk.bendPoints", "[]", "chain:"),
    (
        "org.eclipse.elk.bendPoints",
        "1d 2f",
        "chain:3ff0000000000000,4000000000000000",
    ),
    (
        "org.eclipse.elk.bendPoints",
        "0x1p2 3",
        "chain:4010000000000000,4008000000000000",
    ),
    (
        "org.eclipse.elk.bendPoints",
        "(1, 2;)",
        "chain:3ff0000000000000,4000000000000000",
    ),
    (
        "org.eclipse.elk.bendPoints",
        "1  2",
        "chain:3ff0000000000000,4000000000000000",
    ),
    (
        "org.eclipse.elk.padding",
        "top=1",
        "spacing:3ff0000000000000,0,0,0",
    ),
    ("org.eclipse.elk.padding", "[top=1,,left=2]", "null"),
    (
        "org.eclipse.elk.padding",
        "top=1\u{1}",
        "spacing:3ff0000000000000,0,0,0",
    ),
    (
        "org.eclipse.elk.padding",
        "\u{1}top=1",
        "spacing:3ff0000000000000,0,0,0",
    ),
    ("org.eclipse.elk.padding", "top=inf", "null"),
    (
        "org.eclipse.elk.padding",
        "top=1;bottom=2",
        "spacing:3ff0000000000000,0,4000000000000000,0",
    ),
    (
        "org.eclipse.elk.padding",
        "top = 1 , right= 2",
        "spacing:3ff0000000000000,4000000000000000,0,0",
    ),
    (
        "org.eclipse.elk.padding",
        "[top=1]",
        "spacing:3ff0000000000000,0,0,0",
    ),
    (
        "org.eclipse.elk.padding",
        "{top=1}",
        "spacing:3ff0000000000000,0,0,0",
    ),
    (
        "org.eclipse.elk.padding",
        "(top=1)",
        "spacing:3ff0000000000000,0,0,0",
    ),
    ("org.eclipse.elk.padding", "TOP=1", "spacing:0,0,0,0"),
    ("org.eclipse.elk.padding", "top=1=2", "null"),
    ("org.eclipse.elk.padding", "top", "null"),
    (
        "org.eclipse.elk.padding",
        "left=1d",
        "spacing:0,0,0,3ff0000000000000",
    ),
    (
        "org.eclipse.elk.padding",
        "right=0x1p3",
        "spacing:0,4020000000000000,0,0",
    ),
    (
        "org.eclipse.elk.padding",
        "top=1,b=2",
        "spacing:3ff0000000000000,0,0,0",
    ),
    ("org.eclipse.elk.padding", "", "null"),
];

fn bits(value: f64) -> String {
    format!("{:x}", value.to_bits())
}

/// `PortLabels` to `PORT_LABELS`: the Java name of a constant from its Rust name.
fn java_name(debug: &str) -> String {
    let mut name = String::new();
    for (index, c) in debug.chars().enumerate() {
        if c.is_ascii_uppercase() && index > 0 {
            name.push('_');
        }
        name.push(c.to_ascii_uppercase());
    }
    name
}

fn show(value: Option<Arc<dyn Any + Send + Sync>>) -> String {
    let Some(value) = value else {
        return "null".to_owned();
    };
    if let Some(number) = value.downcast_ref::<f64>() {
        format!("f64:{}", bits(*number))
    } else if let Some(number) = value.downcast_ref::<i32>() {
        format!("Integer:{number}")
    } else if let Some(flag) = value.downcast_ref::<bool>() {
        format!("Boolean:{flag}")
    } else if let Some(direction) = value.downcast_ref::<Direction>() {
        format!("enum:{}", java_name(&format!("{direction:?}")))
    } else if let Some(set) = value.downcast_ref::<EnumSet<SizeConstraint>>() {
        let names: Vec<String> = set
            .iter()
            .map(|constraint| java_name(&format!("{constraint:?}")))
            .collect();
        format!("set:{}", names.join(" "))
    } else if let Some(vector) = value.downcast_ref::<KVector>() {
        format!("vec:{},{}", bits(vector.x), bits(vector.y))
    } else if let Some(chain) = value.downcast_ref::<KVectorChain>() {
        let points: Vec<String> = chain
            .iter()
            .map(|point| format!("{},{}", bits(point.x), bits(point.y)))
            .collect();
        format!("chain:{}", points.join(" "))
    } else if let Some(padding) = value.downcast_ref::<ElkPadding>() {
        format!(
            "spacing:{},{},{},{}",
            bits(padding.top),
            bits(padding.right),
            bits(padding.bottom),
            bits(padding.left)
        )
    } else {
        panic!("unexpected value type")
    }
}

#[test]
fn option_values_are_parsed_like_java() {
    let service = LayoutMetaDataService::get_instance();
    let mut failures = Vec::new();
    for (option, input, expected) in CASES {
        let data = service
            .get_option_data(option)
            .unwrap_or_else(|| panic!("{option} is registered"));
        let actual = show(data.parse_value(input));
        if actual != *expected {
            failures.push(format!(
                "{option} {input:?}: Java {expected}, Rust {actual}"
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

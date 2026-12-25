//! Before/after cases of the statement and argument edits, and round trips on
//! the compatibility corpus.

use rowan::TextRange;

use super::text::text_range;
use super::*;

/// Range of the first occurrence of `code`.
fn at(source: &str, code: &str) -> TextRange {
    let start = source.find(code).expect("code not in the source");
    text_range(start..start + code.len())
}

#[track_caller]
fn applied(source: &str, edits: Result<Vec<TextEdit>, EditError>) -> String {
    apply_edits(source, &edits.expect("edit refused")).expect("edit not applicable")
}

#[track_caller]
fn transformed(source: &str, code: &str, transform: Transform) -> String {
    applied(
        source,
        transform_statement(source, at(source, code), &transform),
    )
}

#[track_caller]
fn moved(source: &str, code: &str, by: [f64; 3]) -> String {
    transformed(source, code, Transform::Translate(by))
}

#[track_caller]
fn changed(source: &str, code: &str, slot: Slot<'_>, change: f64) -> String {
    applied(
        source,
        change_argument(source, at(source, code), slot, change),
    )
}

#[track_caller]
fn assert_refused<T: std::fmt::Debug>(result: Result<T, EditError>, reason: &str) {
    match result {
        Err(EditError::Refused(text)) => assert!(text.contains(reason), "{text}"),
        other => panic!("not refused: {other:?}"),
    }
}

// ------------------------------------------------------------------ text

#[test]
fn numbers_like_a_person_writes_them() {
    for (value, text) in [
        (12.499999999999998, "12.5"),
        (0.1 + 0.2, "0.3"),
        (10.0, "10"),
        (-0.0, "0"),
        (-1e-9, "0"),
        (6.123233995736766e-17, "0"),
        (1.0 / 3.0, "0.333333"),
        (-2.5, "-2.5"),
        (1e12, "1000000000000"),
        (0.000001, "0.000001"),
        (f64::NAN, "undef"),
    ] {
        assert_eq!(format_number(value), text);
    }
}

#[test]
fn edits_are_applied_together() {
    let source = "a = 1;\nb = 2;\n";
    let edit = |range: std::ops::Range<usize>, text: &str| TextEdit::new(range, text);
    // Any order, and the same replacement twice.
    let edits = [edit(11..12, "20"), edit(4..5, "10"), edit(11..12, "20")];
    assert_eq!(apply_edits(source, &edits).unwrap(), "a = 10;\nb = 20;\n");
    // Insertions at one position keep their order.
    let edits = [edit(0..0, "x = 0;\n"), edit(0..0, "y = 0;\n")];
    assert_eq!(
        apply_edits(source, &edits).unwrap(),
        "x = 0;\ny = 0;\na = 1;\nb = 2;\n"
    );
    assert_eq!(
        apply_edits(source, &[edit(0..5, "a = 3"), edit(4..5, "4")]),
        Err(EditError::OverlappingEdits)
    );
    assert_eq!(
        apply_edits(source, &[edit(0..99, "")]),
        Err(EditError::OverlappingEdits)
    );
    assert!(matches!(
        apply_edits(source, &[edit(5..6, "")]),
        Err(EditError::ResultHasSyntaxErrors(_))
    ));
}

#[test]
fn ranges_follow_the_code() {
    let source = "a = 1;\ncube(a);\nsphere(2);\n";
    let edits = [
        TextEdit::new(4..5, "100"),
        TextEdit::insert(7, "translate([1, 0, 0]) "),
        TextEdit::insert(15, " // moved"),
    ];
    let result = apply_edits(source, &edits).unwrap();
    for code in ["cube(a);", "sphere(2);"] {
        let range = map_range(at(source, code), &edits).unwrap();
        assert_eq!(&result[range], code);
    }
    // Changed inside, and replaced.
    let range = at(source, "cube(a);");
    let inside = [TextEdit::new(12..13, "a + 5")];
    let result = apply_edits(source, &inside).unwrap();
    assert_eq!(&result[map_range(range, &inside).unwrap()], "cube(a + 5);");
    assert_eq!(map_range(range, &[TextEdit::new(7..15, ";")]), None);
}

// ------------------------------------------------------- transformations

#[test]
fn transformations_are_written_in_front() {
    let source = "// base\ncube(1); // small\n";
    assert_eq!(
        moved(source, "cube(1);", [1.0, 0.0, -2.5]),
        "// base\ntranslate([1, 0, -2.5]) cube(1); // small\n"
    );
    let cases = [
        (Transform::Rotate([0.0, 90.0, 0.0]), "rotate([0, 90, 0])"),
        (Transform::Scale([1.0, 2.0, 1.0]), "scale([1, 2, 1])"),
        (Transform::Mirror([1.0, 0.0, 0.0]), "mirror([1, 0, 0])"),
        (Transform::Color("red".into()), "color(\"red\")"),
    ];
    for (transform, call) in cases {
        assert_eq!(
            transformed("cube(1);", "cube(1);", transform),
            format!("{call} cube(1);")
        );
    }
    // Nothing to do.
    assert_eq!(moved(source, "cube(1);", [0.0; 3]), source);
    assert_eq!(
        transform_statement(
            source,
            at(source, "cube(1);"),
            &Transform::Translate([f64::NAN, 0.0, 0.0])
        ),
        Err(EditError::NotFinite)
    );
}

#[test]
fn a_literal_translate_is_updated() {
    let source = "translate([1, 2 /* y */, 3]) cube(1);\n";
    let result = "translate([1, 7 /* y */, 3]) cube(1);\n";
    // The object under the translate, or the whole statement.
    assert_eq!(moved(source, "cube(1);", [0.0, 5.0, 0.0]), result);
    let whole = "translate([1, 2 /* y */, 3]) cube(1);";
    assert_eq!(moved(source, whole, [0.0, 5.0, 0.0]), result);

    let braces = "translate([1, 2]) {\n    cube(1);\n}\n";
    assert_eq!(
        moved(braces, "cube(1);", [-1.0, 0.0, 4.0]),
        "translate([0, 2, 4]) {\n    cube(1);\n}\n"
    );
    assert_eq!(
        moved(
            "translate(v = [1, -2, 0]) cube(1);",
            "cube(1);",
            [0.0, 1.0, 0.0]
        ),
        "translate(v = [1, -1, 0]) cube(1);"
    );
    // The number that changes is a literal: the others do not matter.
    assert_eq!(
        moved("translate([w, 0, 0]) cube(1);", "cube(1);", [0.0, 0.0, 3.0]),
        "translate([w, 0, 3]) cube(1);"
    );
}

#[test]
fn a_translate_that_cannot_be_updated_is_nested() {
    assert_eq!(
        moved("translate([w, 0, 0]) cube(1);", "cube(1);", [3.0, 0.0, 0.0]),
        "translate([w, 0, 0]) translate([3, 0, 0]) cube(1);"
    );
    // Something else would move too.
    assert_eq!(
        moved(
            "translate([1, 0, 0]) { cube(1); sphere(1); }",
            "cube(1);",
            [3.0, 0.0, 0.0]
        ),
        "translate([1, 0, 0]) { translate([3, 0, 0]) cube(1); sphere(1); }"
    );
    // The file has its own translate().
    let own = "module translate(v) children();\ntranslate([1, 0, 0]) cube(1);\n";
    assert_eq!(
        moved(own, "cube(1);", [3.0, 0.0, 0.0]),
        "module translate(v) children();\ntranslate([1, 0, 0]) translate([3, 0, 0]) cube(1);\n"
    );
}

#[test]
fn moving_back_removes_the_translate() {
    assert_eq!(
        moved(
            "translate([1, 0, 0]) cube(1);",
            "cube(1);",
            [-1.0, 0.0, 0.0]
        ),
        "cube(1);"
    );
    // A comment would be lost.
    assert_eq!(
        moved(
            "translate([1, 0, 0]) /* why */ cube(1);",
            "cube(1);",
            [-1.0, 0.0, 0.0]
        ),
        "translate([0, 0, 0]) /* why */ cube(1);"
    );
}

#[test]
fn rotations_scales_and_colors_are_updated() {
    let turn = |z| Transform::Rotate([0.0, 0.0, z]);
    assert_eq!(
        transformed("rotate([0, 0, 30]) cube(1);", "cube(1);", turn(15.0)),
        "rotate([0, 0, 45]) cube(1);"
    );
    assert_eq!(
        transformed("rotate(30) cube(1);", "cube(1);", turn(15.0)),
        "rotate(45) cube(1);"
    );
    // Rotations around different axes do not add up.
    assert_eq!(
        transformed("rotate([90, 0, 0]) cube(1);", "cube(1);", turn(15.0)),
        "rotate([90, 0, 0]) rotate([0, 0, 15]) cube(1);"
    );
    assert_eq!(
        transformed(
            "scale(2) cube(1);",
            "cube(1);",
            Transform::Scale([1.0, 1.0, 3.0])
        ),
        "scale([2, 2, 6]) cube(1);"
    );
    assert_eq!(
        transformed(
            "color(\"red\", 0.5) cube(1);",
            "cube(1);",
            Transform::Color("blue".into())
        ),
        "color(\"blue\", 0.5) cube(1);"
    );
    // The outermost color wins.
    assert_eq!(
        transformed(
            "color(c) cube(1);",
            "cube(1);",
            Transform::Color("blue".into())
        ),
        "color(\"blue\") color(c) cube(1);"
    );
}

#[test]
fn modifiers_stay_with_their_statement() {
    assert_eq!(
        moved("#cube(1);", "#cube(1);", [1.0, 0.0, 0.0]),
        "translate([1, 0, 0]) #cube(1);"
    );
    // `!` would hide the new translate.
    assert_eq!(
        moved("!cube(1);", "!cube(1);", [1.0, 0.0, 0.0]),
        "!translate([1, 0, 0]) cube(1);"
    );
    // The range must include them, like the evaluator's.
    assert_eq!(
        transform_statement(
            "#cube(1);",
            at("#cube(1);", "cube(1);"),
            &Transform::Translate([1.0, 0.0, 0.0])
        ),
        Err(EditError::NotAStatement)
    );
}

#[test]
fn statements_without_braces() {
    assert_eq!(
        moved(
            "if (a) cube(1); else sphere(1);",
            "cube(1);",
            [1.0, 0.0, 0.0]
        ),
        "if (a) translate([1, 0, 0]) cube(1); else sphere(1);"
    );
    assert_eq!(
        moved(
            "for (i = [0:3]) let (r = i) cube(r);",
            "let (r = i) cube(r);",
            [1.0, 0.0, 0.0]
        ),
        "for (i = [0:3]) translate([1, 0, 0]) let (r = i) cube(r);"
    );
    assert_eq!(
        moved("module m() cube(1);", "cube(1);", [1.0, 0.0, 0.0]),
        "module m() translate([1, 0, 0]) cube(1);"
    );
}

#[test]
fn broken_files_and_wrong_ranges_are_refused() {
    let broken = "cube(1);\nsphere(;\n";
    assert!(matches!(
        remove_statement(broken, at(broken, "cube(1);")),
        Err(EditError::SourceHasSyntaxErrors(_))
    ));
    let source = "a = 1;\ncube(a);\n";
    for code in ["cube(a)", "a = 1;", "cube", "\ncube(a);"] {
        assert_eq!(
            remove_statement(source, at(source, code)),
            Err(EditError::NotAStatement),
            "{code:?}"
        );
    }
}

// ---------------------------------------------------- boolean operations

#[test]
fn wrapping_in_a_block() {
    let source = "// box\ncube([1, 2, 3]); // body\nsphere(1);\n";
    let wrapped = wrap_in_boolean(
        source,
        at(source, "cube([1, 2, 3]);"),
        BooleanOp::Difference,
        &["cylinder(h = 5, r = 1); // hole", "sphere(2);"],
    );
    assert_eq!(
        applied(source, wrapped),
        "// box\ndifference() {\n    cube([1, 2, 3]); // body\n    \
         cylinder(h = 5, r = 1); // hole\n    sphere(2);\n}\nsphere(1);\n"
    );
}

#[test]
fn wrapped_code_is_indented() {
    let source = "module m() {\n  union() {\n    a();\n\n    text(\"x\n  y\");\n  }\n}\n";
    let statement = "union() {\n    a();\n\n    text(\"x\n  y\");\n  }";
    let edits = wrap_in_boolean(source, at(source, statement), BooleanOp::Intersection, &[]);
    // Two spaces like the rest of the file; the string does not change.
    assert_eq!(
        applied(source, edits),
        "module m() {\n  intersection() {\n    union() {\n      a();\n\n      \
         text(\"x\n  y\");\n    }\n  }\n}\n"
    );
}

#[test]
fn wrapping_keeps_crlf() {
    let source = "cube(1); // a\r\nsphere(1);\r\n";
    let edits = wrap_in_boolean(
        source,
        at(source, "cube(1);"),
        BooleanOp::Union,
        &["sphere(2);"],
    );
    assert_eq!(
        applied(source, edits),
        "union() {\r\n    cube(1); // a\r\n    sphere(2);\r\n}\r\nsphere(1);\r\n"
    );
}

#[test]
fn combining_statements() {
    let source = "cube(1); // body\na = 2;\n// the hole\ntranslate([1, 0, 0])\n    cylinder(a); // through\nsphere(1);\n";
    let cube = at(source, "cube(1);");
    let hole = at(source, "translate([1, 0, 0])\n    cylinder(a);");
    assert_eq!(
        applied(
            source,
            combine_statements(source, &[cube, hole], BooleanOp::Difference)
        ),
        "difference() {\n    cube(1); // body\n    // the hole\n    translate([1, 0, 0])\n        \
         cylinder(a); // through\n}\na = 2;\nsphere(1);\n"
    );
    // The order is that of the list.
    assert_eq!(
        applied(
            source,
            combine_statements(source, &[hole, cube], BooleanOp::Difference)
        ),
        "difference() {\n    // the hole\n    translate([1, 0, 0])\n        cylinder(a); // through\n    \
         cube(1); // body\n}\na = 2;\nsphere(1);\n"
    );
}

#[test]
fn combining_on_one_line_and_with_modifiers() {
    let source = "cube(1); !sphere(1); #cylinder(1);";
    let ranges = ["cube(1);", "!sphere(1);", "#cylinder(1);"].map(|code| at(source, code));
    assert_eq!(
        applied(
            source,
            combine_statements(source, &ranges, BooleanOp::Union)
        ),
        "!union() {\n    cube(1);\n    sphere(1);\n    #cylinder(1);\n}"
    );
}

#[test]
fn attaching_to_an_operation() {
    use BooleanOp::{Difference, Union};
    let attached = |source: &str, code: &str, op: BooleanOp| {
        applied(
            source,
            attach_to_statement(source, at(source, code), op, &["a();", "b();"]),
        )
    };
    // A new operation, unless there is one.
    let wrapped = "difference() {\n    cube(1);\n    a();\n    b();\n}\n";
    assert_eq!(attached("cube(1);\n", "cube(1);", Difference), wrapped);
    let longer = "difference() {\n    cube(1);\n    a();\n    b();\n    a();\n    b();\n}\n";
    assert_eq!(attached(wrapped, wrapped.trim_end(), Difference), longer);
    assert_eq!(attached(wrapped, "cube(1);", Difference), longer);
    // What is taken away is not what the operation applies to.
    assert_eq!(
        attached(wrapped, "a();", Difference)
            .matches("difference()")
            .count(),
        2
    );
    assert!(attached(wrapped, "cube(1);", Union).contains("union() {"));
    let union = "union() { cube(1); sphere(1); }";
    let more = attached(union, "sphere(1);", Union);
    assert_eq!(more.matches("union()").count(), 1, "{more}");
    // `%` takes the object out of the operation.
    let ghost = "difference() { %cube(1); sphere(1); }";
    assert_eq!(
        attached(ghost, "%cube(1);", Difference)
            .matches("difference()")
            .count(),
        2
    );
}

#[test]
fn wrapping_what_is_under_a_call() {
    let wrapped = |source: &str| wrap_children(source, at(source, source), "offset(r = 1)");
    assert_eq!(
        applied(
            "linear_extrude(5) square(2);",
            wrapped("linear_extrude(5) square(2);")
        ),
        "linear_extrude(5) offset(r = 1) square(2);"
    );
    let block = "linear_extrude(5) { square(2); circle(1); }";
    assert_eq!(
        applied(block, wrapped(block)),
        "linear_extrude(5) offset(r = 1) { square(2); circle(1); }"
    );
    assert_refused(wrapped("cube(1);"), "nothing under");
}

#[test]
fn points_of_a_polygon() {
    let source = "w = 10;\npolygon( [[0, 0], [ -5 , w ], [2,3]] , convexity = 2); // mine";
    let call = at(
        source,
        "polygon( [[0, 0], [ -5 , w ], [2,3]] , convexity = 2);",
    );
    let found = find_points(source, call, "points").expect("points");
    assert_eq!(
        found.points,
        [
            [Some(0.0), Some(0.0)],
            [Some(-5.0), None],
            [Some(2.0), Some(3.0)]
        ]
    );
    assert_eq!(found.variable, None);
    let changes = [(1, [Some(4.5), None]), (2, [Some(2.0), Some(-1.0)])];
    assert_eq!(
        applied(source, change_points(source, call, "points", &changes)),
        "w = 10;\npolygon( [[0, 0], [ 4.5 , w ], [2,-1]] , convexity = 2); // mine"
    );
    assert_refused(
        change_points(source, call, "points", &[(1, [None, Some(1.0)])]),
        "not a number",
    );
    assert_refused(
        change_points(source, call, "points", &[(3, [Some(1.0), None])]),
        "only 3 points",
    );

    // In a variable, used twice.
    let source = "p = [[0, 0], [5, 0], [0, 5]];\npolygon(points = p);\npolygon(p);\n";
    let call = at(source, "polygon(points = p);");
    let found = find_points(source, call, "points").expect("points");
    assert_eq!(found.variable, Some(("p".to_string(), 2)));
    assert_eq!(
        applied(
            source,
            change_points(source, call, "points", &[(1, [Some(6.0), Some(1.0)])])
        ),
        source.replace("[5, 0]", "[6, 1]")
    );

    for formula in [
        "polygon([for (i = [0:3]) [i, i * i]]);",
        "polygon(concat([[0, 0]], [[1, 1]]));",
        "polygon([[0, 0, 0], [1, 0], [0, 1]]);",
    ] {
        assert!(find_points(formula, at(formula, formula), "points").is_err());
    }
}

#[test]
fn wrapping_a_statement_in_calls() {
    let calls = "translate([0, 0, 1]) linear_extrude(5)";
    for (source, expected) in [
        ("square(2);", "@ square(2);"),
        ("#square(2);", "#@ square(2);"),
        ("! square(2);", "! @ square(2);"),
        ("if (a) { square(2); }", "@ if (a) { square(2); }"),
    ] {
        assert_eq!(
            applied(source, wrap_in_calls(source, at(source, source), calls)),
            expected.replace('@', calls)
        );
    }
    let source = "square(2);";
    assert!(wrap_in_calls(source, at(source, source), "linear_extrude(").is_err());
}

#[test]
fn only_statements_of_one_block_are_combined() {
    let source = "cube(1);\nif (a) sphere(1); else cylinder(1);\n";
    let cube = at(source, "cube(1);");
    let sphere = at(source, "sphere(1);");
    let cylinder = at(source, "cylinder(1);");
    for ranges in [[cube, sphere], [sphere, cylinder]] {
        assert_eq!(
            combine_statements(source, &ranges, BooleanOp::Union),
            Err(EditError::NotInOneBlock)
        );
    }
    assert_refused(
        combine_statements(source, &[cube, cube], BooleanOp::Union),
        "two different",
    );
    assert_refused(
        combine_statements(source, &[], BooleanOp::Union),
        "no object",
    );
}

#[test]
fn unwrapping() {
    let source = "difference() {\n    cube([\n        1, 2, 3\n    ]); // body\n}\nsphere(1);\n";
    let call = "difference() {\n    cube([\n        1, 2, 3\n    ]); // body\n}";
    assert_eq!(
        applied(source, unwrap_statement(source, at(source, call))),
        "cube([\n    1, 2, 3\n]); // body\nsphere(1);\n"
    );
    let two = "union() { cube(1); sphere(1); }";
    assert_refused(unwrap_statement(two, at(two, two)), "exactly one");
    let comment = "union() { /* a */ cube(1); }";
    assert_refused(unwrap_statement(comment, at(comment, comment)), "comments");
    let before_code = "union() {\n    cube(1); // a\n} sphere(1);";
    assert_refused(
        unwrap_statement(
            before_code,
            at(before_code, "union() {\n    cube(1); // a\n}"),
        ),
        "end up in a comment",
    );
}

// ------------------------------------------------ insertion and removal

#[test]
fn inserting() {
    let source = "union() {\n\tcube(1); // a\n}\nx = 1; sphere(x);";
    let after = |code: &str, new: &str| {
        applied(
            source,
            insert_statement_after(source, at(source, code), new),
        )
    };
    assert_eq!(
        after("cube(1);", "translate([1, 0, 0]) {\n    sphere(2);\n}"),
        "union() {\n\tcube(1); // a\n\ttranslate([1, 0, 0]) {\n\t    sphere(2);\n\t}\n}\nx = 1; sphere(x);"
    );
    assert_eq!(
        after("x = 1;", "cube(2);"),
        "union() {\n\tcube(1); // a\n}\nx = 1; cube(2); sphere(x);"
    );
    assert_eq!(
        applied(source, insert_at_end(source, "cube(3);")),
        format!("{source}\ncube(3);\n")
    );
    assert_eq!(applied("", insert_at_end("", "cube(3);")), "cube(3);\n");
    assert_eq!(
        applied(
            "a = 1;\r\n",
            insert_at_end("a = 1;\r\n", "cube(3);\nsphere(1);")
        ),
        "a = 1;\r\ncube(3);\r\nsphere(1);\r\n"
    );
    for bad in ["", "cube(", "// nothing"] {
        assert!(matches!(
            insert_at_end(source, bad),
            Err(EditError::InvalidSnippet { .. })
        ));
    }
}

#[test]
fn inserting_where_there_is_no_block() {
    let source = "if (a) cube(1); else sphere(1);\n";
    assert_eq!(
        applied(
            source,
            insert_statement_after(source, at(source, "cube(1);"), "cylinder(1);")
        ),
        "if (a) {\n    cube(1);\n    cylinder(1);\n} else sphere(1);\n"
    );
}

#[test]
fn duplicating() {
    let copy = |source: &str, code: &str, placement: Option<&Transform>| {
        applied(
            source,
            duplicate_statement(source, at(source, code), placement),
        )
    };
    let aside = Transform::Translate([5.0, 0.0, 0.0]);
    assert_eq!(
        copy("cube(1); // a\nsphere(1);\n", "cube(1);", Some(&aside)),
        "cube(1); // a\ntranslate([5, 0, 0]) cube(1);\nsphere(1);\n"
    );
    let placed = "translate([1, 0, 0]) cube(1);";
    assert_eq!(
        copy(placed, placed, Some(&aside)),
        "translate([1, 0, 0]) cube(1);\ntranslate([6, 0, 0]) cube(1);"
    );
    assert_eq!(
        copy(placed, "cube(1);", Some(&aside)),
        "translate([1, 0, 0]) {\n    cube(1);\n    translate([5, 0, 0]) cube(1);\n}"
    );
    // A copy next to the first child would be subtracted from it.
    let holes = "difference() {\n    cube(9);\n    sphere(1);\n}\n";
    assert_eq!(
        copy(holes, "cube(9);", None),
        "difference() {\n    union() {\n        cube(9);\n        cube(9);\n    }\n    sphere(1);\n}\n"
    );
    assert_eq!(
        copy(holes, "sphere(1);", None),
        "difference() {\n    cube(9);\n    sphere(1);\n    sphere(1);\n}\n"
    );
    assert_eq!(
        copy("!cube(1);", "!cube(1);", None),
        "!union() {\n    cube(1);\n    cube(1);\n}"
    );
}

#[test]
fn removing() {
    let without =
        |source: &str, code: &str| applied(source, remove_statement(source, at(source, code)));
    let source = "cube(1);\nsphere(1); // gone\n\ncylinder(1);\n";
    assert_eq!(without(source, "sphere(1);"), "cube(1);\n\ncylinder(1);\n");
    assert_eq!(
        without("cube(1); sphere(1); cylinder(1);", "sphere(1);"),
        "cube(1); cylinder(1);"
    );
    // Calls and conditions left with nothing.
    assert_eq!(
        without(
            "a();\nfor (i = [0:2]) translate([i, 0, 0]) {\n    cube(1);\n}\n",
            "cube(1);"
        ),
        "a();\n"
    );
    assert_eq!(without("if (a) cube(1);\nb();\n", "cube(1);"), "b();\n");
    assert_eq!(
        without("if (a) cube(1); else sphere(1);", "cube(1);"),
        "if (a) ; else sphere(1);"
    );
    assert_eq!(
        without("module m() translate([1, 0, 0]) cube(1);", "cube(1);"),
        "module m() ;"
    );
    // The user's module may draw something by itself.
    assert_eq!(without("mine() cube(1);", "cube(1);"), "mine() ;");

    let holes = "difference() { cube(9); sphere(1); }";
    assert_refused(remove_statement(holes, at(holes, "cube(9);")), "subtracted");
    assert_eq!(without(holes, "sphere(1);"), "difference() { cube(9); }");
}

#[test]
fn patterns() {
    let source = "cube(1); // a\n";
    let repeated = |source: &str, code: &str, pattern: Pattern| {
        applied(source, repeat_statement(source, at(source, code), &pattern))
    };
    let line = Pattern::Linear {
        count: 5,
        step: [12.5, 0.0, -1.0],
    };
    assert_eq!(
        repeated(source, "cube(1);", line),
        "for (i = [0:4]) translate([i * 12.5, 0, -i]) cube(1); // a\n"
    );
    // The statement already uses `i`.
    assert_eq!(
        repeated("cube(i);", "cube(i);", line),
        "for (j = [0:4]) translate([j * 12.5, 0, -j]) cube(i);"
    );
    let circle = |count, angle, center| Pattern::Circular {
        count,
        axis: Axis::Z,
        angle,
        center,
    };
    for (pattern, expected) in [
        (
            circle(6, 360.0, [0.0; 3]),
            "for (i = [0:5]) rotate([0, 0, i * 60]) cube(1);",
        ),
        (
            circle(7, 360.0, [0.0; 3]),
            "for (i = [0:6]) rotate([0, 0, i * 360 / 7]) cube(1);",
        ),
        (
            circle(4, 90.0, [10.0, 0.0, 0.0]),
            "for (i = [0:3]) translate([10, 0, 0]) rotate([0, 0, i * 30]) \
             translate([-10, 0, 0]) cube(1);",
        ),
    ] {
        assert_eq!(repeated("cube(1);", "cube(1);", pattern), expected);
    }
    assert_refused(
        repeat_statement(source, at(source, "cube(1);"), &circle(1, 360.0, [0.0; 3])),
        "at least two",
    );
}

#[test]
fn helper_modules_are_added_once() {
    let helper = "// Rounds an edge.\nmodule fillet_edge(p1, p2, r = 1) {\n    cube(r);\n}";
    let source = "cube(1);\n";
    let once = applied(source, add_module(source, helper));
    assert_eq!(once, format!("cube(1);\n\n{helper}\n"));
    assert_eq!(add_module(&once, helper), Ok(Vec::new()));
    // Changed by hand, with the same parameters: still good.
    let edited = "module fillet_edge(p1,p2,r=1) sphere(r);";
    assert_eq!(add_module(edited, helper), Ok(Vec::new()));
    let other = "module fillet_edge(x) sphere(x);";
    assert_refused(add_module(other, helper), "different module 'fillet_edge'");
    for bad in ["cube(1);", "module a() cube(1); module b() cube(1);"] {
        assert!(matches!(
            add_module(source, bad),
            Err(EditError::InvalidSnippet { .. })
        ));
    }
    // Together with the statement that uses it.
    let mut edits = wrap_in_boolean(
        source,
        at(source, "cube(1);"),
        BooleanOp::Difference,
        &["fillet_edge([0, 0, 0], [0, 0, 1]);"],
    )
    .unwrap();
    edits.extend(add_module(source, helper).unwrap());
    assert_eq!(
        apply_edits(source, &edits).unwrap(),
        format!(
            "difference() {{\n    cube(1);\n    fillet_edge([0, 0, 0], [0, 0, 1]);\n}}\n\n{helper}\n"
        )
    );
}

// ------------------------------------------------------------- arguments

#[track_caller]
fn info(source: &str, code: &str, slot: Slot<'_>) -> ArgumentInfo {
    find_argument(source, at(source, code), slot).expect("argument not found")
}

#[test]
fn literal_arguments() {
    let x = Slot::element("size", 0);
    let source = "cube([10, 20, 30], center = true);";
    let found = info(source, source, x);
    assert_eq!(found.kind, ArgumentKind::Literal { value: 10.0 });
    assert_eq!(&source[found.range.unwrap()], "10");
    assert!(!found.shared);
    assert_eq!(
        changed(source, source, x, 2.5),
        "cube([12.5, 20, 30], center = true);"
    );
    // Named arguments leave their place to the positional ones.
    let source = "cylinder(5, r1 = 2, 3);";
    assert_eq!(
        info(source, source, Slot::number("r2")).kind,
        ArgumentKind::Literal { value: 3.0 }
    );
    assert_eq!(
        changed(
            "translate([1, -2, 3]) a();",
            "translate([1, -2, 3]) a();",
            Slot::element("v", 1),
            5.0
        ),
        "translate([1, 3, 3]) a();"
    );
}

#[test]
fn one_number_for_several_sizes() {
    let x = Slot::element("size", 0);
    assert!(info("cube(10);", "cube(10);", x).shared);
    assert_eq!(
        changed("cube(10);", "cube(10);", x, 5.0),
        "cube([15, 10, 10]);"
    );
    assert_eq!(
        changed(
            "square(size = 4);",
            "square(size = 4);",
            Slot::element("size", 1),
            -1.0
        ),
        "square(size = [4, 3]);"
    );
    let source = "s = 10;\ncube(s);\n";
    assert_eq!(
        changed(source, "cube(s);", x, 5.0),
        "s = 10;\ncube([s + 5, s, s]);\n"
    );
    assert_eq!(
        changed(
            "cylinder(h = 5, d = 8);",
            "cylinder(h = 5, d = 8);",
            Slot::number("r2"),
            -1.0
        ),
        "cylinder(h = 5, d1 = 8, d2 = 6);"
    );
    // `size` could be a list.
    let source = "module m(size) cube(size);";
    assert_refused(
        change_argument(source, at(source, "cube(size);"), x, 1.0),
        "a number or a list",
    );
}

#[test]
fn radius_and_diameter() {
    let r = Slot::number("r");
    let found = info("sphere(d = 10);", "sphere(d = 10);", r);
    assert_eq!((found.written_as.as_str(), found.factor), ("d", 2.0));
    assert_eq!(
        changed("sphere(d = 10);", "sphere(d = 10);", r, 1.0),
        "sphere(d = 12);"
    );
    assert_eq!(
        changed("circle(5);", "circle(5);", Slot::number("d"), 1.0),
        "circle(5.5);"
    );
    assert_eq!(
        changed(
            "cylinder(5, d1 = 4, r2 = 1);",
            "cylinder(5, d1 = 4, r2 = 1);",
            Slot::number("r1"),
            1.0
        ),
        "cylinder(5, d1 = 6, r2 = 1);"
    );
    let cone = "cylinder(5, 2, 1);";
    assert_refused(find_argument(cone, at(cone, cone), r), "two ends");
}

#[test]
fn variables() {
    let source = "/* [Box] */\nwidth = 20; // [10:50]\n/* [Hidden] */\nwall = 2;\nsize = [1, 2, 3];\n\
                  module lid() cube([width, 5, wall]);\ncube([width, 5, width - 2 * wall]);\ncube(size);\n";
    let lid = "cube([width, 5, wall]);";
    let found = info(source, lid, Slot::element("size", 0));
    let ArgumentKind::Variable {
        name,
        definition,
        value,
        uses,
        customizer,
    } = found.kind
    else {
        panic!("not a variable");
    };
    assert_eq!((name.as_str(), &source[definition]), ("width", "20"));
    assert_eq!((value, uses, customizer), (Some(20.0), 3, true));
    let result = changed(source, lid, Slot::element("size", 0), 5.0);
    assert_eq!(result, source.replace("width = 20;", "width = 25;"));

    assert!(matches!(
        info(source, lid, Slot::element("size", 2)).kind,
        ArgumentKind::Variable {
            uses: 2,
            customizer: false,
            ..
        }
    ));
    // A vector variable: one of its numbers.
    let result = changed(source, "cube(size);", Slot::element("size", 1), 0.5);
    assert_eq!(result, source.replace("[1, 2, 3]", "[1, 2.5, 3]"));
}

#[test]
fn variables_of_inner_scopes() {
    let h = Slot::number("h");
    let source = "h = 1;\nmodule m(h) cylinder(h);\nmodule n() { h = 2; cylinder(h = h); }\n\
                  for (h = [1, 2]) cylinder(h, 3);\nlet (h = 4) cylinder(h, 5);\n";
    // A parameter or a loop variable has no single value.
    for code in ["cylinder(h);", "cylinder(h, 3);"] {
        assert_eq!(
            info(source, code, h).kind,
            ArgumentKind::Expression { text: "h".into() }
        );
    }
    assert_eq!(
        changed(source, "cylinder(h);", h, 1.0),
        source.replace("cylinder(h);", "cylinder(h + 1);")
    );
    assert_eq!(
        changed(source, "cylinder(h = h);", h, 1.0),
        source.replace("h = 2;", "h = 3;")
    );
    assert_eq!(
        changed(source, "cylinder(h, 5);", h, 1.0),
        source.replace("h = 4", "h = 5")
    );
}

#[test]
fn expressions_get_a_correction() {
    let h = Slot::number("h");
    for (before, change, after) in [
        ("a - 2 * b", 5.0, "a - 2 * b + 5"),
        ("a - 2 * b + 5", 1.5, "a - 2 * b + 6.5"),
        ("a - 2 * b + 5", -5.0, "a - 2 * b"),
        ("a + 5", -8.0, "a - 3"),
        ("a /* x */ + 5", -5.0, "a /* x */ + 0"),
        ("-a", 1.0, "-a + 1"),
        ("f(a)", -1.0, "f(a) - 1"),
        ("a ? 1 : 2", 1.0, "(a ? 1 : 2) + 1"),
        ("(a ? 1 : 2) + 1", -1.0, "(a ? 1 : 2)"),
        ("other_file", 1.0, "other_file + 1"),
    ] {
        let source = format!("cylinder(h = {before}, r = 1);");
        assert_eq!(
            changed(&source, &source, h, change),
            format!("cylinder(h = {after}, r = 1);")
        );
    }
    let source = "h = a * 2;\ncylinder(h);\n";
    assert_eq!(
        changed(source, "cylinder(h);", h, 1.0),
        "h = a * 2 + 1;\ncylinder(h);\n"
    );
    let text = "cylinder(h = \"a\");";
    assert_refused(
        change_argument(text, at(text, text), h, 1.0),
        "not a number",
    );
}

#[test]
fn missing_arguments_are_added() {
    let z = Slot::element("size", 2);
    assert_eq!(
        info("cube();", "cube();", z).kind,
        ArgumentKind::Missing { default: Some(1.0) }
    );
    for (before, slot, change, after) in [
        ("cube();", z, 4.0, "cube([1, 1, 5]);"),
        (
            "cube(center = true);",
            z,
            4.0,
            "cube([1, 1, 5], center = true);",
        ),
        (
            "sphere($fn = 9);",
            Slot::number("r"),
            1.0,
            "sphere($fn = 9, r = 2);",
        ),
        (
            "cylinder(5);",
            Slot::number("d"),
            1.0,
            "cylinder(5, d = 3);",
        ),
        (
            "translate([1, 2]) a();",
            Slot::element("v", 2),
            3.0,
            "translate([1, 2, 3]) a();",
        ),
        (
            "linear_extrude() a();",
            Slot::number("height"),
            -90.0,
            "linear_extrude(height = 10) a();",
        ),
    ] {
        assert_eq!(changed(before, before, slot, change), after);
    }
    // A module of the file, with and without a default value.
    let source = "module peg(d, h = 8) cylinder(h, d = d);\npeg(3);\n";
    assert_eq!(
        changed(source, "peg(3);", Slot::number("h"), 2.0),
        source.replace("peg(3);", "peg(3, h = 10);")
    );
    let source = source.replace("peg(3);", "peg();");
    assert_refused(
        change_argument(&source, at(&source, "peg();"), Slot::number("d"), 1.0),
        "default value is not known",
    );
}

// ---------------------------------------------------------------- corpus

/// The sources of `tests/compat` that parse.
fn corpus() -> Vec<(String, String)> {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/compat");
    let mut files = Vec::new();
    for folder in ["cases", "geometry/cases", "params/cases"] {
        for entry in std::fs::read_dir(format!("{root}/{folder}")).expect("test corpus") {
            let path = entry.expect("test corpus").path();
            if path.extension().is_none_or(|e| e != "scad") {
                continue;
            }
            // Some cases are not UTF-8 or have syntax errors on purpose.
            if let Ok(text) = std::fs::read_to_string(&path)
                && parse(&text).errors().is_empty()
            {
                files.push((path.display().to_string(), text));
            }
        }
    }
    assert!(files.len() > 200, "only {} files", files.len());
    files
}

fn instantiations(source: &str) -> Vec<TextRange> {
    parse(source)
        .syntax()
        .descendants()
        .filter(|n| matches!(n.kind(), MODULE_CALL | IF_STMT))
        .map(|n| n.text_range())
        .collect()
}

/// At most about forty statements per file, spread over it: every edit parses
/// the whole text several times.
fn some_instantiations(source: &str) -> Vec<TextRange> {
    let all = instantiations(source);
    let step = all.len() / 40 + 1;
    all.into_iter().step_by(step).collect()
}

/// The statement that now begins where `old` did: the new outer call.
fn outer_call(source: &str, old: TextRange) -> TextRange {
    instantiations(source)
        .into_iter()
        .find(|r| r.start() == old.start())
        .expect("statement lost")
}

#[test]
fn wrapping_and_unwrapping_statements_gives_the_same_text() {
    for (path, source) in corpus() {
        // Both with the line endings of the file and with CRLF.
        for source in [source.clone(), source.replace('\n', "\r\n")] {
            for range in some_instantiations(&source) {
                let mirror = Transform::Mirror([1.0, 0.0, 0.0]);
                for edits in [
                    transform_statement(&source, range, &mirror),
                    wrap_in_boolean(&source, range, BooleanOp::Union, &[]),
                ] {
                    let edits = edits.unwrap();
                    let context = format!("{path}: {}", &source[range]);
                    let wrapped =
                        apply_edits(&source, &edits).unwrap_or_else(|e| panic!("{context}: {e}"));
                    let outer = outer_call(&wrapped, range);
                    let back = unwrap_statement(&wrapped, outer)
                        .and_then(|edits| apply_edits(&wrapped, &edits))
                        .unwrap_or_else(|e| panic!("{context}: {e}"));
                    assert_eq!(back, source, "{context}");
                }
            }
        }
    }
}

#[test]
fn moving_statements_there_and_back_gives_the_same_text() {
    let there = Transform::Translate([7.0, 0.0, -2.5]);
    let back = Transform::Translate([-7.0, 0.0, 2.5]);
    for (path, source) in corpus() {
        for range in some_instantiations(&source) {
            let edits = transform_statement(&source, range, &there).unwrap();
            let moved = apply_edits(&source, &edits).unwrap();
            // An existing translate may be written in another way (`1.0`).
            if !edits.iter().all(|e| e.range.is_empty()) || source.contains("module translate") {
                continue;
            }
            let outer = outer_call(&moved, range);
            let edits = transform_statement(&moved, outer, &back).unwrap();
            let context = format!("{path}: {}", &source[range]);
            assert_eq!(apply_edits(&moved, &edits).unwrap(), source, "{context}");
        }
    }
}

#[test]
fn removing_or_copying_statements_leaves_code_that_parses() {
    for (path, source) in corpus() {
        for range in some_instantiations(&source) {
            let context = format!("{path}: {}", &source[range]);
            for edits in [
                remove_statement(&source, range),
                duplicate_statement(&source, range, None),
                insert_statement_after(&source, range, "cube(1);"),
            ] {
                match edits {
                    Ok(edits) => {
                        apply_edits(&source, &edits).unwrap_or_else(|e| panic!("{context}: {e}"));
                    }
                    Err(EditError::Refused(_)) => {}
                    Err(e) => panic!("{context}: {e}"),
                }
            }
        }
    }
}

// ------------------------------------------------------------- finding code

#[test]
fn calls_with_one_object_are_followed_inwards() {
    let source = "module scale(x) children();\n\
                  translate([1, 2, 3]) { rotate(5) scale(2) color(\"red\") cube(1); }\n\
                  rotate(9) { cube(1); cube(2); }\n\
                  if (true) sphere(1);";
    let calls = |code: &str| -> Vec<(Option<String>, String)> {
        nested_calls(source, at(source, code))
            .expect("a statement")
            .into_iter()
            .map(|c| {
                let text = &source[usize::from(c.range.start())..usize::from(c.range.end())];
                (c.name, text.to_string())
            })
            .collect()
    };
    let names = |code: &str| -> Vec<Option<String>> {
        calls(code).into_iter().map(|(name, _)| name).collect()
    };
    let name = |n: &str| Some(n.to_string());
    // `scale` is a module of the file: nothing is known about it.
    let first = "translate([1, 2, 3]) { rotate(5) scale(2) color(\"red\") cube(1); }";
    assert_eq!(
        names(first),
        [
            name("translate"),
            name("rotate"),
            None,
            name("color"),
            name("cube")
        ]
    );
    assert_eq!(calls(first)[4].1, "cube(1);");
    assert_eq!(
        names("rotate(9) { cube(1); cube(2); }"),
        [name("rotate")],
        "two objects"
    );
    assert_eq!(names("if (true) sphere(1);"), [None, name("sphere")]);
    assert!(nested_calls(source, at(source, "cube(1)")).is_err());
}

#[test]
fn statements_around_and_after() {
    let source = "difference() {\n  cube(3);\n  x = 1;\n  // hole\n  { sphere(1); }\n  \
                  cylinder(4);\n}\nif (a) circle(2);\nx = 1;\n";
    let text = |range: Option<TextRange>| {
        range.map(|r| &source[usize::from(r.start())..usize::from(r.end())])
    };
    let around = |code: &str| text(statement_around(source, at(source, code)));
    let after = |code: &str| text(statement_after(source, at(source, code)));
    assert!(around("cube(3);").is_some_and(|t| t.starts_with("difference()")));
    assert!(around("sphere(1);").is_some_and(|t| t.starts_with("difference()")));
    assert_eq!(around("circle(2);"), Some("if (a) circle(2);"));
    assert_eq!(around("if (a) circle(2);"), None);
    assert_eq!(after("cube(3);"), Some("cylinder(4);"));
    assert_eq!(after("cylinder(4);"), None);
    let last = |call: &str| {
        text(last_object_in(
            source,
            at(source, &source[..source.find("\nif").expect("if")]),
            call,
        ))
    };
    assert_eq!(last("difference"), Some("cylinder(4);"));
    assert_eq!(last("union"), None);
    let own = "module union() children();\nunion() { cube(1); }";
    assert_eq!(
        last_object_in(own, at(own, "union() { cube(1); }"), "union"),
        None
    );
    assert_eq!(text(last_statement(source)), Some("if (a) circle(2);"));
    assert_eq!(last_statement("x = 1;"), None);
}

#[test]
fn changes_between_texts_follow_the_code() {
    let old = "cube(10);\nsphere(5); // è\n";
    for new in [
        "cube(10);\nsphere(5); // é\n",
        "translate([1, 0, 0]) cube(10);\nsphere(5); // è\n",
        "cube(120);\nsphere(5); // è\n",
        "sphere(5); // è\n",
        "",
        "cube(10);\ncube(10);\nsphere(5); // è\n",
    ] {
        for (from, to) in [(old, new), (new, old)] {
            let edits = text_change(from, to);
            assert_eq!(edits.len(), 1);
            assert_eq!(apply_edits(from, &edits).as_deref(), Ok(to));
        }
    }
    assert!(text_change(old, old).is_empty());
    let new = "translate([1, 0, 0]) cube(10);\nsphere(5); // è\n";
    let moved = map_range(at(old, "sphere(5);"), &text_change(old, new));
    assert_eq!(moved, Some(at(new, "sphere(5);")));
    let moved = map_range(at(old, "cube(10);"), &text_change(old, new));
    assert_eq!(moved, Some(at(new, "cube(10);")));
}

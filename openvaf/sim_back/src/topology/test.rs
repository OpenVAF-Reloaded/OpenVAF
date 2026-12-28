use expect_test::expect_file;
use hir::diagnostics::ConsoleSink;
use hir::CompilationDB;
use indoc::indoc;
use lasso::Rodeo;
use mir::Function;
use stdx::openvaf_test_data;

use crate::context::{Context, OptimiziationStage};
use crate::topology::Topology;

fn compile(src: &str) -> (Function, Topology, String) {
    let db = CompilationDB::new_virtual(src).unwrap();
    let module = crate::collect_modules(&db, false, &mut ConsoleSink::new(&db)).unwrap().remove(0);
    let mut literals = Rodeo::new();
    let mut context = Context::new(&db, &mut literals, &module, &[], true);
    context.compute_outputs(true);
    context.compute_cfg();
    context.optimize(OptimiziationStage::Initial);
    let topology = Topology::new(&mut context);
    assert!(context.func.validate());
    (context.func, topology, module.module.name(&db))
}

fn assert(src: &str) {
    let (func, topology, name) = compile(src);
    println!("{func:?}");
    let test_dir = openvaf_test_data("contributions");
    let topology = format!("{topology:#?}");
    expect_file![test_dir.join(format!("{name}_topology.snap"))].assert_eq(&topology);
    let func = format!("{func:#?}");
    expect_file![test_dir.join(format!("{name}_mir.snap"))].assert_eq(&func)
}

#[test]
fn linear_analog_operators() {
    let src = indoc! {r#"
        `include "disciplines.vams"
        module linear_analog_operators(inout a, inout c);
            electrical a, c;
            parameter real foo=1.0, bar=2.0;
            analog begin
                I(a, c) <+ V(a) + foo*ddt(V(a));
                I(a, c) <+ bar + foo*white_noise(2*bar, "bar");
            end
        endmodule
    "#};

    assert(src);
}

/// This testcase ensures that conditional time derivates are evaluated properly.
/// In general conditions are a bit tricky to handle. We need to create
/// a dedicated internal node for the ddt(x) if it's used in an operating
/// point dependent condition to ensure the internal state gets updated
/// correctly (otherwise there would be discontinuities). This is fairly niche
/// tough and its important to ensure that the more common case (of operting
/// point independent conditions) also work.
#[test]
fn conditional_ddt() {
    cov_mark::check!(conditional_phi);
    let src = indoc! {r#"
        `include "disciplines.vams"
        module conditional_ddt(inout a, inout c);
            electrical a, c;
            parameter real foo=1.0, bar=2.0;
            real tmp;
            analog begin
                I(a, c) <+ V(a);
                tmp = ddt(V(a));
                if (V(a) < 0) begin
                    if (foo < 0) begin
                        if (bar < 0) begin
                            I(a, c)  <+ tmp;
                        end
                    end
                end
                if (foo < 0) begin
                    if (bar < 0) begin
                        I(a, c)  <+ ddt(V(c));
                    end
                end
            end
        endmodule
    "#};

    assert(src);
}
#[test]
fn collapsible_ddt() {
    cov_mark::check!(collapsible_ddt);
    let src = indoc! {r#"
        `include "disciplines.vams"
        module collapsible_ddt(inout a, inout c);
            electrical a, c;
            parameter real foo=1.0;
            real tmp;
            analog begin
                if (foo < 0) begin
                    I(a, c)  <+ V(a) * ddt(V(c));
                end
            end
        endmodule
    "#};

    assert(src);
}

/// Noise doesn't really create its own equation (its just a small
/// signal source) so it can be used in conditions directly and can
/// stay linear even in conditional code.
#[test]
fn conditional_noise() {
    cov_mark::check!(linear_operator);
    let src = indoc! {r#"
        `include "disciplines.vams"
        module conditional_noise(inout a, inout c);
            electrical a, c;
            parameter real foo=1.0, bar=2.0;
            real tmp;
            analog begin
                I(a, c) <+ V(a);
                if (V(a) < 0) begin
                    I(a, c)  <+ white_noise(foo*bar);
                end
            end
        endmodule
    "#};

    assert(src);
}

#[test]
fn unused_noise() {
    cov_mark::check!(dead_noise);
    let src = indoc! {r#"
        `include "disciplines.vams"
        module unused_noise(inout a, inout c);
            electrical a, c;
            parameter real foo=1.0, bar=2.0;
            real tmp;
            analog begin
                tmp = V(a) + white_noise(2);
                if (tmp < 0) begin
                    I(a, c)  <+ V(a);
                end
            end
        endmodule
    "#};

    assert(src);
}

/// This test tests two things:
/// * that a noise source that is used in multiple times is correctly transformed to a noise source.
/// * that the contributions (to external nodes in this case) are correctly transformed to small
///   signal contributions
#[test]
fn correlated_noise() {
    cov_mark::check!(prune_small_signal);
    cov_mark::check!(port_not_small_signal);
    let src = indoc! {r#"
        `include "disciplines.vams"
        module correlated_noise(inout a, inout c);
            electrical a, c;
            parameter real foo=1.0, bar=2.0;
            real correlated_noise;
            analog begin
                correlated_noise = white_noise(foo);
                I(a) <+ V(a) + white_noise(foo) + bar * correlated_noise;
                I(c) <+ correlated_noise;
            end
        endmodule
    "#};

    assert(src);
}

#[test]
fn manual_correlated_noise() {
    cov_mark::check!(node_is_small_signal);
    let src = indoc! {r#"
        `include "disciplines.vams"
        module manual_correlated_noise(inout a, inout c);
            electrical noise, a, c;
            parameter real foo=1.0, bar=2.0;
            real correlated_noise;
            analog begin
                I(noise) <+ V(noise) - white_noise(foo);
                I(a, c) <+ V(a,c) / foo + 2*V(noise);
            end
        endmodule
    "#};

    assert(src);
}

#[test]
fn psp103() {
    let src = indoc! {r#"
        `include "disciplines.vams"
        module psp103(inout GP, inout SI, inout DI);
            electrical NOI, GP, SI, DI;
            branch (NOI) NOII;
            branch (NOI) NOIR;
            branch (NOI) NOIC;
            parameter real nt=0.0, mig=0.0, CGeff=0.0, MULT_i=0.0, migid=0.0, sqid=0.0, c_igid=0.0, sigVds=0.0;
            analog begin
                // subcircuit
                I(NOII) <+ white_noise((nt / mig));
                I(NOIR) <+ V(NOIR) / mig;
                I(NOIC) <+ ddt(CGeff * V(NOIC));
                // noise sources ids, igs, and igd
                I(GP,SI) <+ -ddt(sqrt(MULT_i) * 0.5 * CGeff * V(NOIC));
                I(GP,DI) <+ -ddt(sqrt(MULT_i) * 0.5 * CGeff * V(NOIC));
                I(DI,SI) <+ sigVds * sqrt(MULT_i) * migid * I(NOII);
                I(DI,SI) <+ white_noise(MULT_i * sqid * sqid * (1.0 - c_igid * c_igid));
            end
        endmodule
    "#};

    assert(src);
}

/// Regression test for issue #30: Small signal analysis with constant offset
///
/// This test verifies that when a contribution has a constant offset (like V(pn1) - 1),
/// the node is NOT incorrectly marked as a small signal value. The buggy algorithm
/// speculatively added all candidate nodes to small_signal_vals before analysis,
/// which caused V(pn2) to incorrectly see V(pn1) as a small signal value during
/// its evaluation, leading to V(pn2) being incorrectly marked as small signal.
///
/// The correct behavior is:
/// - V(pn1) - 1 has a constant term, so pn1 is NOT small signal
/// - V(pn2) - V(pn1) depends on pn1 which is NOT small signal, so pn2 is also NOT small signal
/// - Therefore small_signal_vals should be empty
#[test]
fn constant_offset_not_small_signal() {
    let src = indoc! {r#"
        `include "disciplines.vams"
        module constant_offset_not_small_signal(inout pn1, inout pn2);
            electrical pn1, pn2;
            analog begin
                I(pn1) <+ V(pn1) - 1;
                I(pn2) <+ V(pn2) - V(pn1);
            end
        endmodule
    "#};

    let (_, topology, _) = compile(src);
    // The bug would incorrectly add V(pn2) to small_signal_vals because during
    // evaluation it would see V(pn1) as "speculatively" in the set.
    // The correct behavior is that neither node should be in small_signal_vals.
    assert!(
        topology.small_signal_vals.is_empty(),
        "small_signal_vals should be empty but contains {:?}",
        topology.small_signal_vals
    );
}

fn small_signal_count(body: &str) -> usize {
    let src = format!(
        "`include \"disciplines.vams\"\nmodule kcl(inout a, inout c);\n    electrical a, c;\n    \
         electrical q, s, k;\n    branch (a, q) feed;\n    parameter real sw = 1.0;\n    analog \
         begin\n        {body}\n    end\nendmodule\n"
    );
    let (_, topology, _) = compile(&src);
    topology.small_signal_vals.len()
}

/// A node is at zero in the large signal analysis where its Kirchhoff law says so: a flow
/// that is linear in its potential, and beside that nothing that is not at zero itself.
/// What flows through the branches from the node to another node is part of that law, also
/// where the potential of the branch is read nowhere: a source of current, a charge, a
/// source of potential and a branch that is one or the other. With the potential of `q`
/// taken for zero its conductance is in no equation of the large signal analysis, and
/// `I(q) <+ 2.0 * V(q); I(a, q) <+ 1m;` has no solution.
#[test]
fn flow_from_another_node_is_not_small_signal() {
    let mut wrong = Vec::new();
    for (what, body) in [
        ("a constant flow", "I(q) <+ 2.0 * V(q); I(a, q) <+ 1m; I(a, c) <+ 1m * V(q);"),
        ("the other way round", "I(q) <+ 2.0 * V(q); I(q, a) <+ -1m; I(a, c) <+ 1m * V(q);"),
        (
            "a flow of another potential",
            "I(q) <+ 2.0 * V(q); I(a, q) <+ 1m * V(a, c); I(a, c) <+ 1m * V(q);",
        ),
        ("a flow of its own potential", "I(a, q) <+ (V(a) - V(q)) / 1k; I(q) <+ V(q) / 1k;"),
        ("a charge", "I(q) <+ 2.0 * V(q); I(a, q) <+ ddt(1n * V(a, c)); I(a, c) <+ 1m * V(q);"),
        ("a named branch", "I(q) <+ 2.0 * V(q); I(feed) <+ 1m; I(a, c) <+ 1m * V(q);"),
        ("a potential", "I(q) <+ 2.0 * V(q); V(a, q) <+ 0.5; I(a, c) <+ 1m * V(q);"),
        (
            "a potential of zero",
            "I(s) <+ -1.0 * V(a, c); I(q) <+ 2.0 * V(q); V(q, s) <+ 0; I(a, c) <+ 1m * V(q);",
        ),
        (
            "two potentials of zero",
            "I(s) <+ -1.0 * V(a, c); I(q) <+ 2.0 * V(q); V(s, k) <+ 0; V(q, k) <+ 0; I(a, c) <+ \
             1m * V(k);",
        ),
        (
            "a potential or a flow",
            "I(q) <+ 2.0 * V(q); if (sw > 0) V(a, q) <+ 0.5; else I(a, q) <+ 1m; I(a, c) <+ 1m * \
             V(q);",
        ),
        (
            "from a node that is not at zero",
            "I(s) <+ 1.0 * V(s) - 1m; I(q) <+ 2.0 * V(q); I(s, q) <+ 1m * V(s); I(a, c) <+ 1m * \
             V(q);",
        ),
    ] {
        if small_signal_count(body) != 0 {
            wrong.push(what);
        }
    }
    assert!(wrong.is_empty(), "a node with a flow from another node is at zero: {wrong:?}");
}

/// What is at zero stays at zero: a node with noise alone, also where a branch to another
/// node has a noise source, or a flow that is at zero itself
#[test]
fn flow_at_zero_from_another_node_is_small_signal() {
    for (what, body, count) in [
        ("noise alone", "I(q) <+ V(q) - white_noise(sw); I(a, c) <+ 2 * V(q);", 1),
        (
            "noise between two nodes",
            "I(q) <+ V(q) - white_noise(sw); I(s) <+ V(s); I(s, q) <+ white_noise(2 * sw); I(a, \
             c) <+ V(q) + V(s);",
            2,
        ),
        (
            "a flow of a potential that is at zero",
            "I(k) <+ V(k) - white_noise(sw); I(q) <+ V(q); I(s) <+ V(s); I(s, q) <+ 3.0 * V(k); \
             I(a, c) <+ V(q) + V(s);",
            3,
        ),
    ] {
        assert_eq!(small_signal_count(body), count, "{what}");
    }
}

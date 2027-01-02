//! The flows at a node from the branches to other nodes are in its equation.
//!
//! The compiler looks for the nodes that are at zero in the large signal analysis (the nodes
//! of a noise network): a node with a flow that is linear in its potential, and beside that
//! nothing that is not at zero itself. What depends on the potential of such a node is left
//! out of the equations of the large signal analysis.
//!
//! A branch from the node to another node whose potential is read nowhere counts as well: a
//! source of current, a source of potential. With such a branch at `q`, `q` is no such node:
//! its conductance carries what the branch brings.

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::compile_and_load_modules;
use crate::load::{osdi_str, EvalFlags};

/// The flows that leave a and the inner node q of each module are those of its statements
pub fn flow_from_another_node() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    // the potentials of a, b and q, and the flow of the branch that is a source of potential
    let (va, vb, vq, flow) = (1.0, 0.25, 0.375, 1e-3);
    // the statements, and the flows that leave a and q
    let cases = [
        // two resistors, the first written with the potentials of its nodes
        (
            "divider",
            "I(a, q) <+ (V(a) - V(q)) / 1k; I(q) <+ V(q) / 1k;",
            [(va - vq) / 1e3, vq / 1e3 - (va - vq) / 1e3],
        ),
        (
            "of_a_potential",
            "I(q) <+ 2.0 * V(q); I(a, q) <+ 1m * V(a, b);",
            [1e-3 * (va - vb), 2.0 * vq - 1e-3 * (va - vb)],
        ),
        // a source of potential: its flow is an unknown of the simulation
        ("potential", "I(q) <+ 2.0 * V(q); V(a, q) <+ 0.5;", [flow, 2.0 * vq - flow]),
        // a node of a noise network: what depends on its potential is not in these equations
        ("noise", "I(q) <+ V(q) - white_noise(1.0); I(a, q) <+ white_noise(2.0);", [0.0, 0.0]),
    ];

    let mut wrong = Vec::new();
    for compact in [true, false] {
        for (name, body, flows) in &cases {
            let what = format!("compact={compact}, {name}");
            let source = format!(
                "`include \"disciplines.vams\"\nmodule top(a, b);\n    inout a, b;\n    electrical \
                 a, b;\n    electrical q;\n    analog begin\n        {body}\n    end\nendmodule\n"
            );
            let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
                .join(format!("openvaf_small_signal_{compact}_{name}.va"));
            std::fs::write(&root_file, source)?;
            let libs = compile_and_load_modules(&root_file, compact);
            let desc = libs
                .iter()
                .find(|desc| unsafe { osdi_str(desc.name) } == "top")
                .expect("module top was compiled");

            let model = desc.new_model();
            model.process_params()?;
            let mut instance = model.new_instance();
            let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
            for node in sim.nodes.clone() {
                let value = match node {
                    "gnd" => 0.0,
                    "a" => va,
                    "b" => vb,
                    "q" => vq,
                    _ => flow,
                };
                sim.set_voltage(node, value);
            }
            instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
            instance.load_dae(&model, &mut sim);
            for (node, &expected) in ["a", "q"].into_iter().zip(flows) {
                let (leaves, _) = sim.read_residual(node);
                let right = (leaves - expected).abs() <= 1e-12 * expected.abs().max(1e-9);
                if !right {
                    wrong.push(format!(
                        "{what}: {leaves:e} A leaves {node}, expected {expected:e} A"
                    ));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    Ok(())
}

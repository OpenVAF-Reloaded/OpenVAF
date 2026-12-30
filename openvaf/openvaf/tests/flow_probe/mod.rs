//! The flow of the unnamed branch between two nets, read against its direction.
//!
//! "There shall be at most one unnamed branch between any two nets or between a net and
//! implicit ground (in addition to any number of named branches)." (Verilog-AMS 2023, 3.12)
//! So `I(c, a)` is the flow of the branch that `I(a, c) <+ ...` or `V(a, c) <+ ...`
//! contributes to, with the other sign, in front of the contribution as well as behind it.
//!
//! Every module here is 2 ohm from a to c and puts the flow from a to c on b as a potential
//! (1 S from b to ground): with a at 1 V and c at 0 V, 0.5 A enter at a and b is at 0.5 V.

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::compile_and_load_modules;
use crate::load::{osdi_str, EvalFlags, OsdiDescriptor};

/// (module, a net of its own, its statements)
const CASES: [(&str, &str, &str); 5] = [
    ("before_flow_source", "", "x = I(c, a); I(a, c) <+ V(a, c)/2.0; I(b) <+ V(b) + x;"),
    ("in_potential_source", "", "V(a, c) <+ -2.0*I(c, a); I(b) <+ V(b) + I(c, a);"),
    // 0.25 V from a to q and 1.5 ohm from q to c
    (
        "behind_potential_source",
        "electrical q;",
        "V(a, q) <+ 0.25; I(q, c) <+ V(q, c)/1.5; I(b) <+ V(b) + I(q, a);",
    ),
    // the contribution comes first and makes the flow that is read: right before as well
    ("behind_flow_source", "", "I(a, c) <+ V(a, c)/2.0; I(b) <+ V(b) + I(c, a);"),
    ("behind_resistor", "", "V(a, c) <+ 2.0*I(a, c); I(b) <+ V(b) + I(c, a);"),
];

/// Solves `matrix * x = rhs` by elimination; `None` where the matrix has no inverse
fn solve(mut matrix: Vec<Vec<f64>>, mut rhs: Vec<f64>) -> Option<Vec<f64>> {
    let n = rhs.len();
    for k in 0..n {
        let pivot = (k..n).max_by(|&i, &j| matrix[i][k].abs().total_cmp(&matrix[j][k].abs()))?;
        if matrix[pivot][k].abs() < 1e-12 {
            return None;
        }
        matrix.swap(k, pivot);
        rhs.swap(k, pivot);
        for i in k + 1..n {
            let factor = matrix[i][k] / matrix[k][k];
            for j in k..n {
                matrix[i][j] -= factor * matrix[k][j];
            }
            rhs[i] -= factor * rhs[k];
        }
    }
    for k in (0..n).rev() {
        for j in k + 1..n {
            rhs[k] -= matrix[k][j] * rhs[j];
        }
        rhs[k] /= matrix[k][k];
    }
    Some(rhs)
}

/// The flow that enters at a and the potential of b with a at 1 V and c at 0 V, or what is
/// wrong with the equations. They are linear: one step from zero solves them.
fn operating_point(desc: &'static OsdiDescriptor) -> Result<std::result::Result<[f64; 2], String>> {
    let model = desc.new_model();
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
    // what a simulator solves for: b, the net q and the flows of the sources of potential
    let free: Vec<&'static str> =
        sim.nodes.iter().copied().filter(|node| !["gnd", "a", "c"].contains(node)).collect();

    sim.set_voltage("a", 1.0);
    instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
    instance.load_dae(&model, &mut sim);
    let entry = |row: &str, col: &str| {
        let index = |node: &str| sim.nodes.get_index_of(node).unwrap() as u32;
        if sim.jacobian_info.contains(&(index(row), index(col))) {
            sim.read_jacobian(row, col).0
        } else {
            0.0
        }
    };
    let matrix: Vec<Vec<f64>> =
        free.iter().map(|row| free.iter().map(|col| entry(row, col)).collect()).collect();
    let rhs: Vec<f64> = free.iter().map(|node| -sim.read_residual(node).0).collect();
    let Some(values) = solve(matrix, rhs) else {
        return Ok(Err(format!("the matrix of {free:?} has no inverse")));
    };

    sim.clear();
    for (node, value) in free.iter().zip(&values) {
        sim.set_voltage(node, *value);
    }
    instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
    instance.load_dae(&model, &mut sim);
    let rest = free.iter().map(|node| sim.read_residual(node).0.abs()).fold(0.0, f64::max);
    if rest > 1e-12 {
        return Ok(Err(format!("{rest:e} is left over in the equations of {free:?}")));
    }
    Ok(Ok([sim.read_residual("a").0, sim.solve[sim.nodes.get_index_of("b").unwrap()]]))
}

pub fn reversed() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut src = String::from("`include \"disciplines.vams\"\n");
    for (name, net, stmts) in CASES {
        src.push_str(&format!(
            "module {name}(a, b, c);\n    inout a, b, c;\n    electrical a, b, c;\n    {net}\n    \
             real x;\n    analog begin\n        {stmts}\n    end\nendmodule\n"
        ));
    }
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let mut differences: Vec<String> = Vec::new();
    for compact in [false, true] {
        let root_file = tmp_dir.join(format!("openvaf_flow_probe_compact_{compact}_test.va"));
        std::fs::write(&root_file, &src)?;
        let libs = compile_and_load_modules(&root_file, compact);
        assert_eq!(libs.len(), CASES.len());
        for (name, _, stmts) in CASES {
            let desc: &'static OsdiDescriptor = libs
                .iter()
                .find(|desc| unsafe { osdi_str(desc.name) } == name)
                .unwrap_or_else(|| panic!("module {name} was compiled"));
            let at = format!("compact={compact} {name} ({stmts})");
            match operating_point(desc)? {
                Err(wrong) => differences.push(format!("{at}: {wrong}")),
                Ok([flow, b]) => {
                    if (flow - 0.5).abs() > 1e-12 || (b - 0.5).abs() > 1e-12 {
                        differences.push(format!("{at}: {flow} A enter at a and b is at {b} V"));
                    }
                }
            }
        }
    }
    assert!(differences.is_empty(), "0.5 A and 0.5 V are right:\n{}", differences.join("\n"));
    Ok(())
}

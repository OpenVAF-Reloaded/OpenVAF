//! A value of `ddt` that stands more than once in what a branch gets.
//!
//! "The ddt operator computes the time derivative of its argument" (Verilog-AMS 2023,
//! 4.5.4), and its value is a value like any other: `t + t + t` is three times `t`. A
//! `ddt` whose value reaches a contribution through sums, differences and factors that do
//! not depend on the solution is not solved for: its argument is the charge of the branch,
//! with the same sums and factors. That charge is built by walking the uses of the value,
//! each use after the values it is made of. Where one use of the value is made of another
//! use of it (`t + t + t` is `(t + t) + t`), the walk took the sum before its part, and
//! the charge of the part was lost: one `t` instead of three.

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::compile_and_load_modules;
use crate::load::{osdi_str, EvalFlags, OsdiDescriptor};

/// (module, how its current is written, the capacitance in nF, the conductance in mS)
const CASES: [(&str, &str, f64, f64); 9] = [
    ("ddt_factor", "I(a, b) <+ 3*t;", 3.0, 0.0),
    ("ddt_sum", "I(a, b) <+ t + t + t;", 3.0, 0.0),
    ("ddt_calls", "I(a, b) <+ ddt(1n*V(a, b)) + ddt(1n*V(a, b)) + ddt(1n*V(a, b));", 3.0, 0.0),
    ("ddt_scaled", "I(a, b) <+ t + 2*t;", 3.0, 0.0),
    ("ddt_scaled_first", "I(a, b) <+ 2*t + t;", 3.0, 0.0),
    ("ddt_difference", "I(a, b) <+ t - 0.5*t;", 0.5, 0.0),
    ("ddt_negated", "I(a, b) <+ -t - t;", -2.0, 0.0),
    ("ddt_divided", "I(a, b) <+ t/2 + t + V(a, b)*1m;", 1.5, 1.0),
    ("ddt_statements", "I(a, b) <+ V(a, b)*2m; I(a, b) <+ t; I(a, b) <+ t;", 2.0, 2.0),
];

pub fn value_used_twice() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut src = String::from("`include \"disciplines.vams\"\n");
    for (name, current, ..) in CASES {
        src.push_str(&format!(
            "module {name}(a, b);\n    inout a, b;\n    electrical a, b;\n    real t;\n    \
             analog begin\n        t = ddt(1n*V(a, b));\n        {current}\n    end\nendmodule\n"
        ));
    }
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    for compact in [false, true] {
        let root_file = tmp_dir.join(format!("openvaf_ddt_twice_compact_{compact}_test.va"));
        std::fs::write(&root_file, &src)?;
        let libs = compile_and_load_modules(&root_file, compact);
        assert_eq!(libs.len(), CASES.len());
        for (name, current, cap, cond) in CASES {
            let desc: &'static OsdiDescriptor = libs
                .iter()
                .find(|desc| unsafe { osdi_str(desc.name) } == name)
                .unwrap_or_else(|| panic!("module {name} was compiled"));
            // the charge is the argument of the ddt: no unknown is solved for it
            assert_eq!(desc.num_nodes, 2, "compact={compact} {name}");
            for v in [0.5, -0.25, 3.0] {
                let model = desc.new_model();
                model.process_params()?;
                let mut instance = model.new_instance();
                let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
                sim.set_voltage("a", v);
                sim.set_voltage("b", 0.0);
                instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_TRAN);
                instance.load_dae(&model, &mut sim);
                let (i, q) = sim.read_residual("a");
                let (g, c) = sim.read_jacobian("a", "a");
                let at = format!("compact={compact} {name} ({current}) v={v}");
                let close = |val: f64, expected: f64| {
                    (val - expected).abs() <= 1e-12 * expected.abs().max(1e-30)
                };
                assert!(close(q, cap * 1e-9 * v), "{at}: charge {q:e} for {:e}", cap * 1e-9 * v);
                assert!(close(c, cap * 1e-9), "{at}: capacitance {c:e} for {:e}", cap * 1e-9);
                assert!(close(i, cond * 1e-3 * v), "{at}: current {i:e}");
                assert!(close(g, cond * 1e-3), "{at}: conductance {g:e}");
            }
        }
    }
    Ok(())
}

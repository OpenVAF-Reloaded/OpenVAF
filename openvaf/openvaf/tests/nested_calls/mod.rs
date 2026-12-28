//! A call of an analog function in an argument of a call of the same function.
//!
//! "An analog user-defined function call is an operand within an expression." (Verilog-AMS
//! 2023, 4.7.3) A call is compiled in place, and the arguments of a function are the same
//! places for every call of it: the values of all arguments of a call are computed before
//! one of them is put in its place. `sub(10, sub(3, 1))` is 8; where the inner call left its
//! own first argument in the place of the outer one, it was 3 - 2.

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::compile_and_load_modules;
use crate::load::{osdi_str, EvalFlags, OsdiDescriptor};

const FUNCTIONS: &str = r#"
    analog function real sub;
        input x, y;
        real x, y;
        sub = x - y;
    endfunction
    analog function real via;
        input x;
        real x;
        via = sub(x, 1.0);
    endfunction
    analog function real both;
        input x, y;
        output z;
        real x, y, z;
        begin
            z = x*y;
            both = x - y;
        end
    endfunction
"#;

/// (module, how r is made of v, r at v = 1, the derivative of r by v)
const CASES: [(&str, &str, f64, f64); 5] = [
    ("second_argument", "r = sub(10, sub(3, 1))*v;", 8.0, 8.0),
    ("both_arguments", "r = sub(sub(10.0, v), sub(2.0*v, 1.0));", 8.0, -3.0),
    ("through_another", "r = sub(v, via(2.0*v));", 0.0, -1.0),
    // no call of the function in an argument of it: right before as well
    ("output_argument", "r = both(v, 2.0, o) + o;", 1.0, 3.0),
    ("calls_another", "r = via(2.0*v);", 1.0, 2.0),
];

pub fn of_a_function() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let mut src = String::from("`include \"disciplines.vams\"\n");
    for (name, stmt, ..) in CASES {
        src.push_str(&format!(
            "module {name}(a, b);\n    inout a, b;\n    electrical a, b;\n    real v, r, o;\n\
             {FUNCTIONS}    analog begin\n        v = V(a, b);\n        o = 0.0;\n        \
             {stmt}\n        I(a, b) <+ r;\n    end\nendmodule\n"
        ));
    }
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let mut differences: Vec<String> = Vec::new();
    for compact in [false, true] {
        let root_file = tmp_dir.join(format!("openvaf_nested_calls_compact_{compact}_test.va"));
        std::fs::write(&root_file, &src)?;
        let libs = compile_and_load_modules(&root_file, compact);
        assert_eq!(libs.len(), CASES.len());
        for (name, stmt, at_one, slope) in CASES {
            let desc: &'static OsdiDescriptor = libs
                .iter()
                .find(|desc| unsafe { osdi_str(desc.name) } == name)
                .unwrap_or_else(|| panic!("module {name} was compiled"));
            for v in [1.0, -0.5, 2.5] {
                let model = desc.new_model();
                model.process_params()?;
                let mut instance = model.new_instance();
                let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
                sim.set_voltage("a", v);
                sim.set_voltage("b", 0.0);
                instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_DC);
                instance.load_dae(&model, &mut sim);
                let i = sim.read_residual("a").0;
                // a current that does not depend on the voltage has no entry in the Jacobian
                let g = if desc.matrix_entries().is_empty() {
                    0.0
                } else {
                    sim.read_jacobian("a", "a").0
                };
                let expected = at_one + slope * (v - 1.0);
                if (i - expected).abs() > 1e-12 || (g - slope).abs() > 1e-12 {
                    differences.push(format!(
                        "compact={compact} {name} ({stmt}) v={v}: {i} A and {g} S, \
                         {expected} and {slope} are right"
                    ));
                }
            }
        }
    }
    assert!(
        differences.is_empty(),
        "{} differences:\n{}",
        differences.len(),
        differences.join("\n")
    );
    Ok(())
}

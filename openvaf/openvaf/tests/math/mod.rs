//! The math functions and operators: the value of a function and its derivative, as the
//! module loads them into the residual and the Jacobian of the mock simulator, compared with
//! the formula.

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::compile_and_load_modules;
use crate::load::EvalFlags;

// ceil() and hypot() of a value that is known only when the module is evaluated. With
// constant arguments the compiler works the value out itself and makes no call.
pub fn ceil_hypot() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module ceil_test(a, b);
    inout a, b;
    electrical a, b;
    analog I(a, b) <+ ceil(V(a, b)) + 10.0 * $ceil(-V(a, b));
endmodule

module hypot_test(a, b);
    inout a, b;
    electrical a, b;
    parameter real p = 4.0;
    analog I(a, b) <+ hypot(V(a, b), p) + 10.0 * $hypot(p, 2.0 * V(a, b));
endmodule
"#;
    let root_file: Utf8PathBuf =
        Utf8PathBuf::try_from(std::env::temp_dir())?.join("openvaf_ceil_hypot_test.va");
    std::fs::write(&root_file, SRC)?;
    // with and without -s
    for compact in [true, false] {
        let libs = compile_and_load_modules(&root_file, compact);
        assert_eq!(libs.len(), 2);
        // (voltage, current, its derivative by the voltage). The derivative of ceil() is
        // zero, so that module has no entry in the Jacobian.
        let ceil = [(2.5, 3.0 - 20.0, None), (-2.5, -2.0 + 30.0, None), (3.0, 3.0 - 30.0, None)];
        let hypot = |v: f64| {
            let (h1, h2) = (v.hypot(4.0), 4.0f64.hypot(2.0 * v));
            (v, h1 + 10.0 * h2, Some(v / h1 + 10.0 * 4.0 * v / h2))
        };
        let hypot = [hypot(3.0), hypot(-1.5), hypot(0.25)];
        for (desc, points) in libs.iter().zip([ceil, hypot]) {
            let model = desc.new_model();
            model.process_params()?;
            let mut instance = model.new_instance();
            let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
            for (v, current, conductance) in points {
                sim.clear();
                sim.set_voltage("a", v);
                sim.set_voltage("b", 0.0);
                let ret = instance.eval(&model, &mut sim, EvalFlags::empty());
                assert!(ret.is_empty(), "compact = {compact}, V = {v}: eval returned {ret:?}");
                instance.load_dae(&model, &mut sim);
                let i = sim.read_residual("a").0;
                assert!((i - current).abs() < 1e-12, "compact = {compact}, V = {v}: I = {i}");
                if let Some(conductance) = conductance {
                    let g = sim.read_jacobian("a", "a").0;
                    assert!(
                        (g - conductance).abs() < 1e-12,
                        "compact = {compact}, V = {v}: g = {g}"
                    );
                }
            }
        }
    }
    Ok(())
}

// $clog2(x) is the ceiling of log2(x), the argument taken as unsigned, and 0 for x = 0
// as in IEEE 1364: 0, 0, 1, 2, 3, 4 for 0, 1, 2, 3, 8, 9 and 32 for -1. The same with
// constants (the compiler works the value out), with a parameter and with an argument known
// only when the module is evaluated.
pub fn clog2() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module clog2_test(a, b);
    inout a, b;
    electrical a, b;
    parameter integer p = 8;
    integer ok, k;
    analog begin
        ok = 0;
        k = floor(V(a, b));
        // constants
        if ($clog2(0) == 0) ok = ok + 1;
        if ($clog2(1) == 0) ok = ok + 2;
        if ($clog2(2) == 1) ok = ok + 4;
        if ($clog2(3) == 2) ok = ok + 8;
        if ($clog2(8) == 3) ok = ok + 16;
        if ($clog2(9) == 4) ok = ok + 32;
        if ($clog2(-1) == 32) ok = ok + 64;
        // parameter
        if ($clog2(p) == 3) ok = ok + 128;
        // known when evaluated
        I(a, b) <+ $clog2(k) + 1000.0 * ok;
    end
endmodule
"#;
    let root_file: Utf8PathBuf =
        Utf8PathBuf::try_from(std::env::temp_dir())?.join("openvaf_clog2_test.va");
    std::fs::write(&root_file, SRC)?;
    // with and without -s
    for compact in [true, false] {
        let libs = compile_and_load_modules(&root_file, compact);
        assert_eq!(libs.len(), 1);
        let desc = &libs[0];
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        // (voltage, $clog2(floor(voltage)))
        let points = [
            (0.5, 0.0),
            (1.5, 0.0),
            (2.5, 1.0),
            (3.5, 2.0),
            (8.5, 3.0),
            (9.5, 4.0),
            (1024.5, 10.0),
            (1025.5, 11.0),
            (-0.5, 32.0),
        ];
        for (v, clog2) in points {
            sim.clear();
            sim.set_voltage("a", v);
            sim.set_voltage("b", 0.0);
            let ret = instance.eval(&model, &mut sim, EvalFlags::empty());
            assert!(ret.is_empty(), "compact = {compact}, V = {v}: eval returned {ret:?}");
            instance.load_dae(&model, &mut sim);
            let i = sim.read_residual("a").0;
            assert_eq!(i, clog2 + 1000.0 * 255.0, "compact = {compact}, V = {v}");
        }
    }
    Ok(())
}

// expm1(x) = exp(x) - 1 and ln1p(x) = ln(1 + x) (VAMS-2023) and their derivatives exp(x) and
// 1 / (1 + x), of an argument known only when the module is evaluated and of constants (the
// compiler works the value out). At x = 1e-10 both keep full precision, where exp(x) - 1 and
// ln(1 + x) are off in the 8th digit.
pub fn expm1_ln1p() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module expm1_test(a, b);
    inout a, b;
    electrical a, b;
    analog I(a, b) <+ expm1(V(a, b)) + 10.0 * $expm1(-V(a, b));
endmodule

module ln1p_test(a, b);
    inout a, b;
    electrical a, b;
    analog I(a, b) <+ ln1p(V(a, b)) + 10.0 * $ln1p(0.5 * V(a, b));
endmodule

module const_test(a, b);
    inout a, b;
    electrical a, b;
    analog I(a, b) <+ (expm1(1e-10) + 10.0 * ln1p(1e-10)) * 1e10 * V(a, b);
endmodule
"#;
    let root_file: Utf8PathBuf =
        Utf8PathBuf::try_from(std::env::temp_dir())?.join("openvaf_expm1_ln1p_test.va");
    std::fs::write(&root_file, SRC)?;
    let expm1 = |v: f64| (v, v.exp_m1() + 10.0 * (-v).exp_m1(), v.exp() - 10.0 * (-v).exp());
    let ln1p = |v: f64| {
        let current = v.ln_1p() + 10.0 * (0.5 * v).ln_1p();
        (v, current, 1.0 / (1.0 + v) + 10.0 * 0.5 / (1.0 + 0.5 * v))
    };
    let g = (1e-10f64.exp_m1() + 10.0 * 1e-10f64.ln_1p()) * 1e10;
    // with and without -s
    for compact in [true, false] {
        let libs = compile_and_load_modules(&root_file, compact);
        assert_eq!(libs.len(), 3);
        // (voltage, current, its derivative by the voltage)
        let points = [
            [expm1(-0.5), expm1(1e-10), expm1(2.0)],
            [ln1p(-0.5), ln1p(1e-10), ln1p(2.0)],
            [(-0.5, -0.5 * g, g), (1e-10, 1e-10 * g, g), (2.0, 2.0 * g, g)],
        ];
        for (desc, points) in libs.iter().zip(points) {
            let model = desc.new_model();
            model.process_params()?;
            let mut instance = model.new_instance();
            let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
            for (v, current, conductance) in points {
                sim.clear();
                sim.set_voltage("a", v);
                sim.set_voltage("b", 0.0);
                let ret = instance.eval(&model, &mut sim, EvalFlags::empty());
                assert!(ret.is_empty(), "compact = {compact}, V = {v}: eval returned {ret:?}");
                instance.load_dae(&model, &mut sim);
                let (i, g) = (sim.read_residual("a").0, sim.read_jacobian("a", "a").0);
                assert!(
                    (i - current).abs() <= 1e-14 * current.abs(),
                    "compact = {compact}, V = {v}: I = {i}, expected {current}"
                );
                assert!(
                    (g - conductance).abs() <= 1e-14 * conductance.abs(),
                    "compact = {compact}, V = {v}: g = {g}, expected {conductance}"
                );
            }
        }
    }
    Ok(())
}

// The derivatives of atan2(y, x): x / (x^2 + y^2) by y and -y / (x^2 + y^2) by x.
pub fn atan2_derivative() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module atan2_test(a, b);
    inout a, b;
    electrical a, b;
    parameter real p = 2.0;
    real v;
    analog begin
        v = V(a, b);
        I(a, b) <+ atan2(v, p) + 10.0 * atan2(p, v) + 100.0 * $atan2(v, 0.5 * v + 1.0);
    end
endmodule
"#;
    let root_file: Utf8PathBuf =
        Utf8PathBuf::try_from(std::env::temp_dir())?.join("openvaf_atan2_derivative_test.va");
    std::fs::write(&root_file, SRC)?;
    // with and without -s
    for compact in [true, false] {
        let libs = compile_and_load_modules(&root_file, compact);
        assert_eq!(libs.len(), 1);
        let desc = &libs[0];
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        for v in [-1.0f64, 0.5, 3.0] {
            let w = 0.5 * v + 1.0;
            let current = v.atan2(2.0) + 10.0 * 2.0f64.atan2(v) + 100.0 * v.atan2(w);
            let conductance = 2.0 / (v * v + 4.0) - 10.0 * 2.0 / (v * v + 4.0)
                + 100.0 * (w - 0.5 * v) / (v * v + w * w);
            sim.clear();
            sim.set_voltage("a", v);
            sim.set_voltage("b", 0.0);
            let ret = instance.eval(&model, &mut sim, EvalFlags::empty());
            assert!(ret.is_empty(), "compact = {compact}, V = {v}: eval returned {ret:?}");
            instance.load_dae(&model, &mut sim);
            let (i, g) = (sim.read_residual("a").0, sim.read_jacobian("a", "a").0);
            assert!((i - current).abs() < 1e-10, "compact = {compact}, V = {v}: I = {i}");
            assert!(
                (g - conductance).abs() < 1e-10,
                "compact = {compact}, V = {v}: g = {g}, expected {conductance}"
            );
        }
    }
    Ok(())
}

// The derivatives of the modulus of two reals, x % y = x - trunc(x / y) * y:
// 1 by x and -trunc(x / y) by y, away from the points where x / y is an integer.
pub fn real_modulus_derivative() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module rem_test(a, b);
    inout a, b;
    electrical a, b;
    parameter real p = 2.0;
    real v;
    analog begin
        v = V(a, b);
        I(a, b) <+ (v % p) + 10.0 * (7.5 % (v + 3.0)) + 100.0 * ((2.0 * v) % (0.5 * v + 3.0));
    end
endmodule
"#;
    let root_file: Utf8PathBuf = Utf8PathBuf::try_from(std::env::temp_dir())?
        .join("openvaf_real_modulus_derivative_test.va");
    std::fs::write(&root_file, SRC)?;
    // with and without -s
    for compact in [true, false] {
        let libs = compile_and_load_modules(&root_file, compact);
        assert_eq!(libs.len(), 1);
        let desc = &libs[0];
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        for v in [-2.3f64, 0.5, 3.25] {
            let (x, y) = (2.0 * v, 0.5 * v + 3.0);
            let current = v % 2.0 + 10.0 * (7.5 % (v + 3.0)) + 100.0 * (x % y);
            let conductance =
                1.0 - 10.0 * (7.5 / (v + 3.0)).trunc() + 100.0 * (2.0 - 0.5 * (x / y).trunc());
            sim.clear();
            sim.set_voltage("a", v);
            sim.set_voltage("b", 0.0);
            let ret = instance.eval(&model, &mut sim, EvalFlags::empty());
            assert!(ret.is_empty(), "compact = {compact}, V = {v}: eval returned {ret:?}");
            instance.load_dae(&model, &mut sim);
            let (i, g) = (sim.read_residual("a").0, sim.read_jacobian("a", "a").0);
            assert!((i - current).abs() < 1e-10, "compact = {compact}, V = {v}: I = {i}");
            assert!(
                (g - conductance).abs() < 1e-10,
                "compact = {compact}, V = {v}: g = {g}, expected {conductance}"
            );
        }
    }
    Ok(())
}

// *, / and % have equal precedence and associate left to right (Verilog-AMS 2023, 4.2.2).
pub fn modulus_precedence() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module rem_precedence(a, b);
    inout a, b;
    electrical a, b;
    parameter real x = 2.5;
    parameter real c = x * 10 % 10;
    analog begin
        I(a, b) <+ 26 / 4 % 5 * 2;
        I(a, b) <+ ddt(c * V(a, b));
    end
endmodule
"#;
    let root_file: Utf8PathBuf =
        Utf8PathBuf::try_from(std::env::temp_dir())?.join("openvaf_modulus_precedence_test.va");
    std::fs::write(&root_file, SRC)?;
    for compact in [true, false] {
        let libs = compile_and_load_modules(&root_file, compact);
        assert_eq!(libs.len(), 1);
        let desc = &libs[0];
        for (x, c) in [(None, 5.0), (Some(-2.25), -2.5)] {
            let model = desc.new_model();
            if let Some(x) = x {
                model.set_real_param(desc.param_id("x"), x);
            }
            model.process_params()?;
            let mut instance = model.new_instance();
            let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
            sim.set_voltage("a", 0.5);
            let ret = instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_TRAN);
            assert!(ret.is_empty(), "eval returned {ret:?}");
            instance.load_dae(&model, &mut sim);
            assert_eq!(sim.read_jacobian("a", "a").1, c, "compact={compact}, x={x:?}");
            // Integer division gives 6, then 6 % 5 = 1 and 1 * 2 = 2.
            assert_eq!(sim.read_residual("a"), (2.0, c * 0.5), "compact={compact}, x={x:?}");
        }
    }
    Ok(())
}

// ~ is the bitwise negation: ~5 is -6, ~0 is -1 (Verilog-AMS 2023, 4.2.9).
pub fn bitwise_negation() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module bitnot_test(a, b);
    inout a, b;
    electrical a, b;
    parameter integer k = 5;
    integer n, m;
    analog begin
        n = ~k;
        m = ~5 & 15;
        I(a, b) <+ (n + 100.0 * m + 10000.0 * (~0)) * V(a, b);
    end
endmodule
"#;
    let root_file: Utf8PathBuf =
        Utf8PathBuf::try_from(std::env::temp_dir())?.join("openvaf_bitwise_negation_test.va");
    std::fs::write(&root_file, SRC)?;
    // with and without -s
    for compact in [true, false] {
        let libs = compile_and_load_modules(&root_file, compact);
        assert_eq!(libs.len(), 1);
        let desc = &libs[0];
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        sim.set_voltage("a", 1.0);
        sim.set_voltage("b", 0.0);
        instance.eval(&model, &mut sim, EvalFlags::empty());
        instance.load_dae(&model, &mut sim);
        // ~5 = -6, ~5 & 15 = 10, ~0 = -1
        let g = -6.0 + 100.0 * 10.0 - 10000.0;
        assert_eq!(sim.read_residual("a").0, g, "compact = {compact}");
    }
    Ok(())
}

// >> shifts zeroes in from the left (Verilog-AMS 2023, 4.2.11), also where the compiler
// works the value out itself: -8 >> 1 is 2147483644 with constants as with parameters.
pub fn shift_right_constant() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module shr_test(a, b);
    inout a, b;
    electrical a, b;
    parameter integer m = -8;
    integer c, r;
    analog begin
        c = (-8) >> 1;
        r = m >> 1;
        I(a, b) <+ ((c == 2147483644 ? 1.0 : 0.0) + (r == 2147483644 ? 10.0 : 0.0)
            + (c == r ? 100.0 : 0.0)) * V(a, b);
    end
endmodule
"#;
    let root_file: Utf8PathBuf =
        Utf8PathBuf::try_from(std::env::temp_dir())?.join("openvaf_shift_right_constant_test.va");
    std::fs::write(&root_file, SRC)?;
    // with and without -s
    for compact in [true, false] {
        let libs = compile_and_load_modules(&root_file, compact);
        assert_eq!(libs.len(), 1);
        let desc = &libs[0];
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        sim.set_voltage("a", 1.0);
        sim.set_voltage("b", 0.0);
        instance.eval(&model, &mut sim, EvalFlags::empty());
        instance.load_dae(&model, &mut sim);
        assert_eq!(sim.read_residual("a").0, 111.0, "compact = {compact}");
    }
    Ok(())
}

// A shift by 32 or more gives 0. The amount is unsigned, so a negative amount is a large
// one. The same with constants (the compiler works the value out), with parameters and with
// an amount known only when the module is evaluated.
pub fn shift_out_of_range() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module shift_range_test(a, b);
    inout a, b;
    electrical a, b;
    parameter integer s = 32, t = 40, neg = -1, h = 31;
    integer ok, k;
    analog begin
        ok = 0;
        k = floor(32.0 * V(a, b));
        // constants
        if ((1 << 32) == 0) ok = ok + 1;
        if ((-1 >> 32) == 0) ok = ok + 2;
        if ((1 << -1) == 0) ok = ok + 4;
        if ((1 << 31) == -2147483647 - 1) ok = ok + 8;
        if ((-1 >> 31) == 1) ok = ok + 16;
        // parameters
        if ((1 << s) == 0) ok = ok + 32;
        if ((-1 >> t) == 0) ok = ok + 64;
        if ((1 << neg) == 0) ok = ok + 128;
        if ((1 << h) == -2147483647 - 1) ok = ok + 256;
        if ((-1 >> h) == 1) ok = ok + 512;
        // known when evaluated: k is 32
        if ((1 << k) == 0 && (-1 >> k) == 0 && (1 << (k - 1)) == -2147483647 - 1)
            ok = ok + 1024;
        I(a, b) <+ ok * V(a, b);
    end
endmodule
"#;
    let root_file: Utf8PathBuf =
        Utf8PathBuf::try_from(std::env::temp_dir())?.join("openvaf_shift_out_of_range_test.va");
    std::fs::write(&root_file, SRC)?;
    // with and without -s
    for compact in [true, false] {
        let libs = compile_and_load_modules(&root_file, compact);
        assert_eq!(libs.len(), 1);
        let desc = &libs[0];
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        sim.set_voltage("a", 1.0);
        sim.set_voltage("b", 0.0);
        instance.eval(&model, &mut sim, EvalFlags::empty());
        instance.load_dae(&model, &mut sim);
        assert_eq!(sim.read_residual("a").0, 2047.0, "compact = {compact}");
    }
    Ok(())
}

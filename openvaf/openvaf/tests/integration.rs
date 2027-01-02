use std::f64::consts;
use std::ffi::OsStr;
use std::path::Path;

use camino::{Utf8Path, Utf8PathBuf};
use expect_test::expect_file;
use float_cmp::assert_approx_eq;
use mini_harness::{harness, Result};
use openvaf::{CompilationDestination, CompilationTermination, LLVMCodeGenOptLevel};
use stdx::{ignore_dev_tests, openvaf_test_data, project_root};
use target::spec::Target;

use crate::load::{
    load_osdi_lib, EvalFlags, EvalRetFlags, OsdiDescriptor, OsdiInstance, MODULEFLAG_COMPACT,
    MODULEFLAG_FINAL_STEP, MODULEFLAG_INITIAL_STEP,
};
use crate::mock_sim::{MockSimulation, ALPHA};

mod ddt;
mod display;
mod jacobian_const;
mod laplace;
mod load;
mod math;
mod mock_sim;
mod natures;
mod random;
mod small_signal;

fn absdelay_maxdelay_offset_test() -> Result<()> {
    const SRC: &str = r#"`include "constants.vams"
`include "disciplines.vams"

module absdelay_mix(A,B,C);
    inout A, B, C;
    electrical A,B,C;

    branch (A,B) br_a_b;
    branch (B,C) br_b_c;

    parameter real td = 1e-9 from [0:inf];
    parameter real tdmax = 2e-9 from [0:inf];

    analog begin
        I(br_a_b) <+ absdelay(V(br_a_b), td);
        I(br_b_c) <+ absdelay(V(br_b_c), td, tdmax);
    end
endmodule
"#;
    let root_file: Utf8PathBuf =
        Utf8PathBuf::try_from(std::env::temp_dir())?.join("openvaf_absdelay_maxdelay_test.va");
    std::fs::write(&root_file, SRC)?;
    let descr = compile_and_load(&root_file);
    println!("absdelay_count = {}", descr.absdelay_count);
    assert_eq!(descr.absdelay_count, 2);
    let slots =
        unsafe { std::slice::from_raw_parts(descr.absdelays, descr.absdelay_count as usize) };
    for (i, s) in slots.iter().enumerate() {
        println!(
            "slot {i}: y_node={} z_node={} td_offset={} maxdelay_offset={}",
            s.y_node, s.z_node, s.td_offset, s.maxdelay_offset
        );
    }
    let no_max = slots.iter().find(|s| s.maxdelay_offset == u32::MAX).unwrap();
    let has_max = slots.iter().find(|s| s.maxdelay_offset != u32::MAX).unwrap();
    assert_eq!(no_max.maxdelay_offset, u32::MAX, "2-arg slot must have maxdelay_offset == MAX");
    assert_ne!(has_max.maxdelay_offset, u32::MAX, "3-arg slot must have a real maxdelay_offset");
    assert_ne!(
        has_max.maxdelay_offset, has_max.td_offset,
        "maxdelay_offset must differ from td_offset"
    );
    Ok(())
}

fn compile_and_load(root_file: &Utf8Path) -> &'static OsdiDescriptor {
    let libs = compile_and_load_modules(root_file, true);
    assert_eq!(libs.len(), 1);
    &libs[0]
}

/// `compact` disables full Verilog-A (`-s`)
fn compile_and_load_modules(root_file: &Utf8Path, compact: bool) -> &'static [OsdiDescriptor] {
    compile_and_load_modules_with(&compile_opts(root_file, compact))
}

fn compile_and_load_modules_with(opts: &openvaf::Opts) -> &'static [OsdiDescriptor] {
    let res = openvaf::compile(opts).unwrap();
    let lib_file = match res {
        CompilationTermination::Compiled { lib_file } => lib_file,
        CompilationTermination::FatalDiagnostic => {
            panic!("openvaf: compilation of {} failed", opts.input);
        }
    };
    unsafe { load_osdi_lib(&lib_file).unwrap() }
}

/// Whether `root_file` compiles without errors (`compact` disables `-s`)
fn compiles(root_file: &Utf8Path, compact: bool) -> bool {
    let res = openvaf::compile(&compile_opts(root_file, compact)).unwrap();
    matches!(res, CompilationTermination::Compiled { .. })
}

fn compile_opts(root_file: &Utf8Path, compact: bool) -> openvaf::Opts {
    // A library stays loaded until the test process exits, and Windows does not let the linker
    // overwrite a loaded library: the builds with and without -s go to different files.
    let lib_file = root_file.with_extension(if compact { "osdi" } else { "full.osdi" });
    openvaf::Opts {
        defines: Vec::new(),
        codegen_opts: Vec::new(),
        lints: Vec::new(),
        input: root_file.to_path_buf(),
        output: CompilationDestination::Path { lib_file },
        include: Vec::new(),
        opt_lvl: LLVMCodeGenOptLevel::LLVMCodeGenLevelAggressive,
        target: Target::host_target().expect(
            "Failed to determine host target. This architecture may not be supported by OpenVAF. \
             Supported targets include: x86_64-unknown-linux, aarch64-unknown-linux, riscv64-unknown-linux, etc."
        ),
        target_cpu: "native".to_owned(),
        dry_run: false,
        dump_mir: false,
        dump_unopt_mir: false,
        dump_ir: false,
        dump_unopt_ir: false,
        compact,
        dump_hs: false,
        ieee1364: false,
    }
}

// fn integration_test(dir: &str) -> Result {
//     let path: Utf8PathBuf = project_root().join("integration_tests").try_into().unwrap();
//     let name = dir.to_lowercase();
//     let main_file = path.join(dir).join(format!("{name}.va"));
//     let device = compile_and_load(&main_file);

//     Ok(())
// }

fn integration_test(dir: &Path) -> Result {
    let name = dir.file_name().unwrap().to_str().unwrap().to_lowercase();
    let main_file = dir.join(format!("{name}.va"));
    test_descriptor(&main_file)?;
    Ok(())
}

/// Test a single Verilog-A file directly (for VACASK models)
/// Uses "vacask_" prefix for snapshot names to avoid conflicts with OpenVAF models
fn vacask_test(file: &Path) -> Result {
    test_descriptor_with_prefix(file, "vacask_")?;
    Ok(())
}

/// Test a single Verilog-A file with SPICE naming prefix
fn vacask_spice_test(file: &Path) -> Result {
    test_descriptor_with_prefix(file, "vacask_spice_")?;
    Ok(())
}

/// Test a single Verilog-A file with simplified SPICE naming prefix
fn vacask_spice_sn_test(file: &Path) -> Result {
    test_descriptor_with_prefix(file, "vacask_spice_sn_")?;
    Ok(())
}

/// Filter to only include .va files
fn is_va_file(path: &Path) -> bool {
    path.extension() == Some(OsStr::new("va"))
}

/// Get path to VACASK devices directory
fn vacask_devices() -> std::path::PathBuf {
    project_root().join("external/vacask/devices")
}

fn test_descriptor(main_file: &Path) -> Result<&'static OsdiDescriptor> {
    test_descriptor_with_prefix(main_file, "")
}

fn test_descriptor_with_prefix(main_file: &Path, prefix: &str) -> Result<&'static OsdiDescriptor> {
    let main_file: &Utf8Path = main_file.try_into().unwrap();
    let name = main_file.file_stem().unwrap();
    let desc = compile_and_load(main_file);
    let expect = format!("{desc:?}");
    let test_dir = openvaf_test_data("osdi");
    expect_file![test_dir.join(format!("{prefix}{name}.snap"))].assert_eq(&expect);
    let default_model = desc.new_model();
    default_model.process_params()?;
    let mut instance = default_model.new_instance();
    instance.process_params(&default_model, desc.num_terminals, 300.0)?;
    Ok(desc)
}

macro_rules! assert_approx_eq {
    ($val: expr, $resist: expr, $react: expr) => {
        let (resist, react) = $val;
        let resist_ref: f64 = $resist;
        if (resist - resist_ref).abs() / resist.min(resist_ref) >= 0.01 {
            float_cmp::assert_approx_eq!(f64, resist, resist_ref, epsilon = 1e-10)
        }
        let react_ref: f64 = $react;
        if (react - react_ref).abs() / react.min(react_ref) >= 0.01 {
            float_cmp::assert_approx_eq!(f64, react, react_ref, epsilon = 1e-10)
        }
    };
}

fn test_limit() -> Result<()> {
    // skipping in CI for now as we don't have a toolchain there
    // currently
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const KB: f64 = 1.3806488e-23;
    const Q: f64 = 1.602176565e-19;
    const VT: f64 = KB * 300.0 / Q;
    const IS: f64 = 1e-12;
    const CJ0: f64 = 10e-9;
    let vcrit = VT * f64::ln(VT / (consts::SQRT_2 * IS));
    let check_dae_equations = |sim: &MockSimulation, vd_lim, vd| {
        let id = |vd| IS * (f64::exp(vd / VT) - 1.0);
        let id_vd = |vd| IS / VT * f64::exp(vd / VT);
        let cj = |vd| CJ0 * vd;
        assert_approx_eq!(sim.read_jacobian("A", "A"), id_vd(vd_lim), CJ0);
        assert_approx_eq!(sim.read_jacobian("C", "C"), id_vd(vd_lim), CJ0);
        assert_approx_eq!(sim.read_jacobian("A", "C"), -id_vd(vd_lim), -CJ0);
        assert_approx_eq!(sim.read_jacobian("C", "A"), -id_vd(vd_lim), -CJ0);
        assert_approx_eq!(
            sim.read_residual("A"),
            id(vd_lim) - id_vd(vd_lim) * (vd_lim - vd),
            cj(vd_lim) - CJ0 * (vd_lim - vd)
        );
        assert_approx_eq!(
            sim.read_residual("C"),
            id_vd(vd_lim) * (vd_lim - vd) - id(vd_lim),
            CJ0 * (vd_lim - vd) - cj(vd_lim)
        );
    };

    let check_spice_equations = |sim: &MockSimulation, vd_lim, vd| {
        let id = |vd| IS * (f64::exp(vd / VT) - 1.0);
        let id_vd = |vd| IS / VT * f64::exp(vd / VT);
        let cj = |vd| CJ0 * vd;
        assert_approx_eq!(
            sim.read_residual("A"),
            id_vd(vd_lim) * vd_lim - id(vd_lim) + ALPHA * (CJ0 * vd_lim - cj(vd_lim)),
            0.0
        );
        assert_approx_eq!(
            sim.read_residual("C"),
            id_vd(vd_lim) * (vd_lim - vd) - id(vd_lim),
            CJ0 * (vd_lim - vd) - cj(vd_lim)
        );
        assert_approx_eq!(sim.read_jacobian("A", "A"), id_vd(vd_lim) + ALPHA * CJ0, 0.0);
        assert_approx_eq!(sim.read_jacobian("C", "C"), id_vd(vd_lim) + ALPHA * CJ0, 0.0);
        assert_approx_eq!(sim.read_jacobian("A", "C"), -id_vd(vd_lim) - ALPHA * CJ0, 0.0);
        assert_approx_eq!(sim.read_jacobian("C", "A"), -id_vd(vd_lim) - ALPHA * CJ0, 0.0);
    };

    // compile model and setup simulation
    let desc = test_descriptor(&openvaf_test_data("osdi").join("diode_lim.va"))?;
    let model = desc.new_model();
    model.set_real_param(1, IS);
    model.set_real_param(5, CJ0);
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;

    instance.eval(&model, &mut sim, EvalFlags::INIT_LIM | EvalFlags::ENABLE_LIM);
    instance.load_dae(&model, &mut sim);
    check_dae_equations(&sim, vcrit, 0.0);
    sim.clear();
    instance.load_spice(&model, &mut sim);
    check_spice_equations(&sim, vcrit, 0.0);

    sim.next_iter();
    sim.set_voltage("A", 2.0 * vcrit);
    instance.eval(&model, &mut sim, EvalFlags::ENABLE_LIM);
    instance.load_dae(&model, &mut sim);
    check_dae_equations(&sim, 1.5 * vcrit, 2.0 * vcrit);
    sim.clear();
    instance.load_spice(&model, &mut sim);
    check_spice_equations(&sim, 1.5 * vcrit, 2.0 * vcrit);
    Ok(())
}

macro_rules! assert_approx_eq {
    ($val: expr, $expect: expr) => {
        let resist = $val;
        let resist_ref: f64 = $expect;
        if (resist - resist_ref).abs() / resist.min(resist_ref) >= 0.01 {
            float_cmp::assert_approx_eq!(f64, resist, resist_ref, epsilon = 1e-10)
        }
    };
}

fn test_noise() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    // skipping in CI for now as we don't have a toolchain there
    // currently
    const MFACTOR: f64 = 2.0;
    const PWR: f64 = 3.0;
    const EXP: f64 = 7.0;
    const V_AC: f64 = 13.0;

    // compile model and setup simulation
    let desc = test_descriptor(&openvaf_test_data("osdi").join("noise.va"))?;
    let model = desc.new_model();
    model.set_real_param(0, MFACTOR);
    model.set_real_param(1, PWR);
    model.set_real_param(2, EXP);
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;

    sim.set_voltage("a", V_AC);
    instance.eval(&model, &mut sim, EvalFlags::empty());
    for freq in 1..10 {
        let freq = freq as f64;
        instance.load_noise(&model, &mut sim, freq);
        let white_noise1 = MFACTOR * PWR * V_AC;
        let white_noise2 = MFACTOR * PWR * PWR * V_AC;
        let flickr_noise1 = MFACTOR * V_AC * PWR * PWR / (freq.powf(EXP));
        let flickr_noise2 = MFACTOR * PWR * PWR / (freq.powf(EXP * V_AC));
        assert_approx_eq!(sim.read_noise(0), white_noise1);
        assert_approx_eq!(sim.read_noise(1), white_noise2);
        assert_approx_eq!(sim.read_noise(2), flickr_noise1);
        assert_approx_eq!(sim.read_noise(3), flickr_noise2);
    }
    Ok(())
}

// Enhancement-2: indirect branch assignment `V(out) : V(pin,nin) == 0` (ideal op-amp).
// The implicit equation must be `V(pin,nin) = 0`, independent of V(out), and V(out) must
// follow the implicit unknown through the voltage branch.
fn indirect_opamp_test() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module indirect_opamp(out, pin, nin);
    inout out, pin, nin;
    electrical out, pin, nin;
    analog
        V(out) : V(pin,nin) == 0;
endmodule
"#;
    let root_file: Utf8PathBuf =
        Utf8PathBuf::try_from(std::env::temp_dir())?.join("openvaf_indirect_opamp_test.va");
    std::fs::write(&root_file, SRC)?;
    let desc = compile_and_load(&root_file);
    let model = desc.new_model();
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
    const V_OUT: f64 = 0.7;
    const V_PIN: f64 = 1.3;
    const V_NIN: f64 = 0.2;
    const I_OUT: f64 = 2e-3;
    const V_IMPLICIT: f64 = 0.5;
    sim.set_voltage("out", V_OUT);
    sim.set_voltage("pin", V_PIN);
    sim.set_voltage("nin", V_NIN);
    sim.set_voltage("flow(out)", I_OUT);
    sim.set_voltage("implicit_equation_0", V_IMPLICIT);
    instance.eval(&model, &mut sim, EvalFlags::empty());
    instance.load_dae(&model, &mut sim);

    // KCL at out: the branch current flows out of the node
    assert_eq!(sim.read_residual("out"), (I_OUT, 0.0));
    assert_eq!(sim.read_residual("pin"), (0.0, 0.0));
    assert_eq!(sim.read_residual("nin"), (0.0, 0.0));
    // branch equation: V(out) follows the implicit unknown
    assert_approx_eq!(sim.read_residual("flow(out)").0, V_IMPLICIT - V_OUT);
    // implicit equation: V(pin,nin) - 0, independent of V(out)
    assert_approx_eq!(sim.read_residual("implicit_equation_0").0, V_PIN - V_NIN);

    assert_eq!(sim.read_jacobian("out", "flow(out)"), (1.0, 0.0));
    assert_eq!(sim.read_jacobian("flow(out)", "out"), (-1.0, 0.0));
    assert_eq!(sim.read_jacobian("flow(out)", "implicit_equation_0"), (1.0, 0.0));
    assert_eq!(sim.read_jacobian("implicit_equation_0", "pin"), (1.0, 0.0));
    assert_eq!(sim.read_jacobian("implicit_equation_0", "nin"), (-1.0, 0.0));
    // exactly the five entries above (index 0 is the ground placeholder)
    assert_eq!(sim.jacobian_info.len(), 6);
    Ok(())
}

// With full Verilog-A (`-s`) `@(initial_step)` / `@(final_step)` run their body only when the
// INITIAL_STEP / FINAL_STEP eval flag is set, and with a phase list only when one of the phases
// is the current analysis. With compact-model Verilog-A (no `-s`) the bodies run in every
// evaluation.
fn step_events_test() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module step_events(a, b, c, e, d);
    inout a, b, c, e, d;
    electrical a, b, c, e, d;
    real x_any, x_ph, x_keep, x_fin;
    analog begin
        x_any = 1.0;
        x_ph = 1.0;
        x_fin = 1.0;
        @(initial_step)
            x_any = 2.0;
        @(initial_step("dc", "tran"))
            x_ph = 3.0;
        // hidden state with -s: set only in the initial step
        @(initial_step)
            x_keep = 5.0;
        @(final_step("tran"))
            x_fin = 7.0;
        I(a, d) <+ x_any * V(a, d);
        I(b, d) <+ x_ph * V(b, d);
        I(c, d) <+ x_keep * V(c, d);
        I(e, d) <+ x_fin * V(e, d);
    end
endmodule
"#;
    // (flags, expected x_any, expected x_ph, expected x_fin)
    let cases = [
        (EvalFlags::empty(), 1.0, 1.0, 1.0),
        (EvalFlags::ANALYSIS_TRAN, 1.0, 1.0, 1.0),
        (EvalFlags::INITIAL_STEP, 2.0, 1.0, 1.0),
        (EvalFlags::INITIAL_STEP | EvalFlags::ANALYSIS_DC, 2.0, 3.0, 1.0),
        (EvalFlags::INITIAL_STEP | EvalFlags::ANALYSIS_TRAN, 2.0, 3.0, 1.0),
        (EvalFlags::INITIAL_STEP | EvalFlags::ANALYSIS_NOISE, 2.0, 1.0, 1.0),
        (EvalFlags::FINAL_STEP, 1.0, 1.0, 1.0),
        (EvalFlags::FINAL_STEP | EvalFlags::ANALYSIS_DC, 1.0, 1.0, 1.0),
        (EvalFlags::FINAL_STEP | EvalFlags::ANALYSIS_TRAN, 1.0, 1.0, 7.0),
    ];
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;

    for compact in [false, true] {
        let root_file = tmp_dir.join(format!("openvaf_step_events_compact_{compact}_test.va"));
        std::fs::write(&root_file, SRC)?;
        let libs = compile_and_load_modules(&root_file, compact);
        assert_eq!(libs.len(), 1);
        let desc = &libs[0];
        // set regardless of -s: without it the simulator may still signal the steps
        let step_flags = MODULEFLAG_INITIAL_STEP | MODULEFLAG_FINAL_STEP;
        assert_eq!(desc.module_flags & step_flags, step_flags, "compact={compact}");
        let compact_flag = if compact { MODULEFLAG_COMPACT } else { 0 };
        assert_eq!(desc.module_flags & MODULEFLAG_COMPACT, compact_flag, "compact={compact}");
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        let mut eval = |flags: EvalFlags| {
            sim.clear();
            instance.eval(&model, &mut sim, flags);
            instance.load_dae(&model, &mut sim);
            ["a", "b", "c", "e"].map(|node| sim.read_jacobian(node, node))
        };

        if !compact {
            // the accepted state starts at the initializer (0) and is never accepted here
            for (flags, x_any, x_ph, x_fin) in cases {
                let x_keep = if flags.contains(EvalFlags::INITIAL_STEP) { 5.0 } else { 0.0 };
                let expected = [(x_any, 0.0), (x_ph, 0.0), (x_keep, 0.0), (x_fin, 0.0)];
                assert_eq!(eval(flags), expected, "-s, {flags:?}");
            }
            // the value set in the initial step persists once it is accepted
            eval(EvalFlags::INITIAL_STEP);
            instance.accept(&model, 0.0, 0.0);
            assert_eq!(eval(EvalFlags::ANALYSIS_TRAN)[2], (5.0, 0.0), "-s, x_keep accepted");
        } else {
            for (flags, ..) in cases {
                let expected = [(2.0, 0.0), (3.0, 0.0), (5.0, 0.0), (7.0, 0.0)];
                assert_eq!(eval(flags), expected, "no -s, {flags:?}");
            }
        }
    }
    Ok(())
}

// With full Verilog-A (`-s`) the output of each slew() call site is hidden state. If dt != 0
// and $abstime != 0 its change from the accepted output is limited to [neg_rate*dt,
// pos_rate*dt] and its derivative is zero while limited. Otherwise it follows the input.
fn slew_test() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module slew_test(a, b);
    inout a, b;
    electrical a, b;
    analog begin
        I(a) <+ slew(V(a), 1e3);
        I(b) <+ slew(V(b), 1e3, -2e3);
    end
endmodule
"#;
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let root_file = tmp_dir.join("openvaf_slew_test.va");
    std::fs::write(&root_file, SRC)?;
    let libs = compile_and_load_modules(&root_file, false);
    assert_eq!(libs.len(), 1);
    let desc = &libs[0];
    let model = desc.new_model();
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;

    // (abstime, dt, V(a) = V(b), expected I(a), dI(a)/dV(a), expected I(b), dI(b)/dV(b))
    let steps = [
        // operating point: follows the input
        (0.0, 0.0, 1.0, 1.0, 1.0, 1.0, 1.0),
        // rising by at most 1e3 * 1e-4 = 0.1
        (1e-4, 1e-4, 2.0, 1.1, 0.0, 1.1, 0.0),
        (2e-4, 1e-4, 2.0, 1.2, 0.0, 1.2, 0.0),
        // within the limits: follows the input
        (3e-4, 1e-4, 1.25, 1.25, 1.0, 1.25, 1.0),
        // falling by at most 1e3 * 1e-4 = 0.1 (a) and 2e3 * 1e-4 = 0.2 (b)
        (4e-4, 1e-4, 0.0, 1.15, 0.0, 1.05, 0.0),
    ];
    for (abstime, dt, v, ia, ga, ib, gb) in steps {
        sim.abstime = abstime;
        sim.dt = dt;
        sim.set_voltage("a", v);
        sim.set_voltage("b", v);
        sim.clear();
        instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_TRAN);
        instance.load_dae(&model, &mut sim);
        assert_approx_eq!(sim.read_residual("a").0, ia);
        assert_approx_eq!(sim.read_residual("b").0, ib);
        assert_eq!(sim.read_jacobian("a", "a").0, ga, "t={abstime}");
        assert_eq!(sim.read_jacobian("b", "b").0, gb, "t={abstime}");
        instance.accept(&model, abstime, dt);
    }
    Ok(())
}

// With full Verilog-A (`-s`) each last_crossing() call site keeps the times of the last
// rising/falling crossings (-1 if none) as hidden state. A crossing is detected if dt > 0 and
// the input changed its sign since the last accepted point (a zero has the sign of the last
// nonzero value). Its time is interpolated linearly.
fn last_crossing_test() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module last_crossing_test(a, r, f);
    inout a, r, f;
    electrical a, r, f;
    analog begin
        I(a) <+ last_crossing(V(a));
        I(r) <+ last_crossing(V(r), 1);
        I(f) <+ last_crossing(V(f), -1);
    end
endmodule
"#;
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let root_file = tmp_dir.join("openvaf_last_crossing_test.va");
    std::fs::write(&root_file, SRC)?;
    let libs = compile_and_load_modules(&root_file, false);
    assert_eq!(libs.len(), 1);
    let desc = &libs[0];
    let model = desc.new_model();
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;

    // (abstime, dt, input, expected any, rising, falling crossing time)
    let steps = [
        // operating point: no crossings
        (0.0, 0.0, -1.0, -1.0, -1.0, -1.0),
        // rising from -1 to 1, crossing halfway
        (1e-4, 1e-4, 1.0, 0.5e-4, 0.5e-4, -1.0),
        // zero is not a crossing
        (2e-4, 1e-4, 0.0, 0.5e-4, 0.5e-4, -1.0),
        // falling from zero (last nonzero value positive), crossing at the last point
        (3e-4, 1e-4, -3.0, 2e-4, 0.5e-4, 2e-4),
        (4e-4, 1e-4, -1.0, 2e-4, 0.5e-4, 2e-4),
    ];
    for (abstime, dt, v, any, rising, falling) in steps {
        sim.abstime = abstime;
        sim.dt = dt;
        sim.set_voltage("a", v);
        sim.set_voltage("r", v);
        sim.set_voltage("f", v);
        sim.clear();
        instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_TRAN);
        instance.load_dae(&model, &mut sim);
        assert_approx_eq!(sim.read_residual("a").0, any);
        assert_approx_eq!(sim.read_residual("r").0, rising);
        assert_approx_eq!(sim.read_residual("f").0, falling);
        instance.accept(&model, abstime, dt);
    }
    Ok(())
}

// With full Verilog-A (`-s`) the input of each transition() call site is hidden state. Eval
// stores $abstime + td, tr, tf, and time_tol for the simulator. If dt > 0 the output is read
// from the slot written by the simulator (derivative zero), otherwise it is the input. Accept
// clears tbegin (-1) if dt == 0 or the input did not change.
fn transition_test() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module transition_test(a, b, c, d);
    inout a, b, c, d;
    electrical a, b, c, d;
    parameter real td = 1e-6;
    parameter real tneg = -1e-6;
    analog begin
        I(a) <+ transition(V(a), td, 2e-6, 3e-6, 1e-9);
        // tf defaults to tr
        I(b) <+ transition(V(b), 0, 4e-6);
        I(c) <+ transition(V(c));
        // negative arguments are clamped to 0
        I(d) <+ transition(V(d), tneg, -2e-6, 2 * tneg, -1e-9);
    end
endmodule
"#;
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let root_file = tmp_dir.join("openvaf_transition_test.va");
    std::fs::write(&root_file, SRC)?;
    let libs = compile_and_load_modules(&root_file, false);
    assert_eq!(libs.len(), 1);
    let desc = &libs[0];
    assert_eq!(desc.transitions().len(), 4);
    let model = desc.new_model();
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
    let nodes = ["a", "b", "c", "d"];
    // (tbegin, tr, tf, time_tol) of every call site
    let slots = |instance: &OsdiInstance| {
        desc.transitions()
            .iter()
            .map(|t| {
                [t.tbegin_offset, t.tr_offset, t.tf_offset, t.time_tol_offset]
                    .map(|off| instance.read_f64(off))
            })
            .collect::<Vec<_>>()
    };
    let accepted = |instance: &OsdiInstance| -> Vec<f64> {
        desc.transitions().iter().map(|t| instance.read_f64(t.input_accepted_offset)).collect()
    };
    let pending = |instance: &OsdiInstance| -> Vec<f64> {
        desc.transitions().iter().map(|t| instance.read_f64(t.input_pending_offset)).collect()
    };

    // initialized by setup_instance: no transition posted
    assert_eq!(slots(&instance), vec![[-1.0, 0.0, 0.0, 0.0]; 4]);
    assert_eq!(accepted(&instance), vec![0.0; 4]);

    // (abstime, dt, input, output slots, expected output, derivative, tbegin after accept)
    let steps = [
        // operating point: follows the input, tbegin is cleared
        (0.0, 0.0, 1.0, [9.0; 4], [1.0; 4], 1.0, [-1.0; 4]),
        // input changed: output from the simulator, the transition stays posted
        (
            1e-6,
            1e-6,
            2.0,
            [1.25, 1.5, 1.75, 1.875],
            [1.25, 1.5, 1.75, 1.875],
            0.0,
            [2e-6, 1e-6, 1e-6, 1e-6],
        ),
        // input unchanged: tbegin is cleared
        (2e-6, 1e-6, 2.0, [1.5, 2.0, 2.0, 2.0], [1.5, 2.0, 2.0, 2.0], 0.0, [-1.0; 4]),
    ];
    for (abstime, dt, v, outputs, expected, deriv, tbegin) in steps {
        sim.abstime = abstime;
        sim.dt = dt;
        for (i, node) in nodes.iter().enumerate() {
            sim.set_voltage(node, v);
            instance.set_transition_output(i, outputs[i]);
        }
        sim.clear();
        instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_TRAN);
        instance.load_dae(&model, &mut sim);
        for (i, node) in nodes.iter().enumerate() {
            assert_approx_eq!(sim.read_residual(node).0, expected[i]);
            assert_eq!(sim.read_jacobian(node, node).0, deriv, "t={abstime} {node}");
        }
        let expected_slots = vec![
            [abstime + 1e-6, 2e-6, 3e-6, 1e-9],
            [abstime, 4e-6, 4e-6, 0.0],
            [abstime, 0.0, 0.0, 0.0],
            [abstime, 0.0, 0.0, 0.0],
        ];
        assert_eq!(slots(&instance), expected_slots, "t={abstime} before accept");
        assert_eq!(pending(&instance), vec![v; 4], "t={abstime} before accept");
        instance.accept(&model, abstime, dt);
        let after: Vec<f64> = slots(&instance).iter().map(|s| s[0]).collect();
        assert_eq!(after, tbegin, "t={abstime} after accept");
        assert_eq!(accepted(&instance), vec![v; 4], "t={abstime}");
    }

    // without -s transition() is a passthrough (a new file, the library is loaded only once)
    let root_file = tmp_dir.join("openvaf_transition_compact_test.va");
    std::fs::write(&root_file, SRC)?;
    let libs = compile_and_load_modules(&root_file, true);
    let desc = &libs[0];
    assert!(desc.transitions().is_empty());
    let model = desc.new_model();
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
    sim.abstime = 1e-6;
    sim.dt = 1e-6;
    for node in nodes {
        sim.set_voltage(node, 2.0);
    }
    instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_TRAN);
    instance.load_dae(&model, &mut sim);
    for node in nodes {
        assert_eq!(sim.read_residual(node).0, 2.0, "no -s, {node}");
        assert_eq!(sim.read_jacobian(node, node).0, 1.0, "no -s, {node}");
    }
    Ok(())
}

fn discontinuity_test() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module discontinuity_test(a, b);
    inout a, b;
    electrical a, b;
    parameter integer deg = -1;
    analog function real mylim;
        input vnew, vold, vmax;
        real vnew, vold, vmax;
        begin
            mylim = vnew;
            if (vnew > vmax) begin
                mylim = vmax;
                $discontinuity(-1);
            end
        end
    endfunction
    analog begin
        if (V(a, b) > 1)
            $discontinuity(2);
        // larger than the slot: ignored
        if (V(a, b) > 1)
            $discontinuity(4);
        if (V(a, b) > 2)
            $discontinuity;
        if (V(a, b) > 3)
            $discontinuity(deg);
        // ignored: negative and not inside $limit
        $discontinuity(-1);
        $discontinuity(-3);
        I(a, b) <+ $limit(V(a, b), mylim, 5.0);
    end
endmodule

// only -1 inside $limit sets the limiting flag
module discontinuity_lim_test(a, b);
    inout a, b;
    electrical a, b;
    analog function real lim_p1;
        input vnew, vold, vmax;
        real vnew, vold, vmax;
        begin
            lim_p1 = vnew;
            if (vnew > vmax)
                $discontinuity(1);
        end
    endfunction
    analog function real lim_m2;
        input vnew, vold, vmax;
        real vnew, vold, vmax;
        begin
            lim_m2 = vnew;
            if (vnew > vmax)
                $discontinuity(-2);
        end
    endfunction
    analog function real lim_m1;
        input vnew, vold, vmax;
        real vnew, vold, vmax;
        begin
            lim_m1 = vnew;
            if (vnew > vmax)
                $discontinuity(-1);
        end
    endfunction
    analog begin
        I(a, b) <+ $limit(V(a, b), lim_p1, 1.0) + $limit(V(a, b), lim_m2, 2.0)
            + $limit(V(a, b), lim_m1, 3.0);
    end
endmodule

// no slot: only negative constants, -1 inside $limit sets just the limiting flag
module no_discontinuity_test(a, b);
    inout a, b;
    electrical a, b;
    analog function real lim_m1;
        input vnew, vold, vmax;
        real vnew, vold, vmax;
        begin
            lim_m1 = vnew;
            if (vnew > vmax)
                $discontinuity(-1);
        end
    endfunction
    analog begin
        $discontinuity(-1);
        $discontinuity(-2 - 1);
        I(a, b) <+ $limit(V(a, b), lim_m1, 1.0);
    end
endmodule
"#;
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let root_file = tmp_dir.join("openvaf_discontinuity_test.va");
    std::fs::write(&root_file, SRC)?;
    let libs = compile_and_load_modules(&root_file, false);
    assert_eq!(libs.len(), 3);
    let find = |name: &str| libs.iter().find(|desc| unsafe { load::osdi_str(desc.name) } == name);

    // evaluates the steps (voltage, slot after eval, limited) in order
    let run = |name: &str, steps: &[(f64, i32, bool)]| -> Result<()> {
        let desc = find(name).unwrap();
        let offset = desc.discontinuity_offset;
        assert_ne!(offset, u32::MAX, "{name}");
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        for &(v, slot, limited) in steps {
            sim.next_iter();
            sim.set_voltage("a", v);
            let ret = instance.eval(&model, &mut sim, EvalFlags::ENABLE_LIM);
            assert_eq!(instance.read_i32(offset), slot, "{name} V={v}");
            let lim = ret.contains(EvalRetFlags::EVAL_RET_FLAG_LIM);
            assert_eq!(lim, limited, "{name} V={v}");
        }
        Ok(())
    };
    // the last step checks that the slot is reset at every eval
    let steps = [
        (0.0, -1, false),
        (1.5, 2, false),
        (2.5, 0, false),
        (3.5, 0, false),
        (6.0, 0, true),
        (0.0, -1, false),
    ];
    run("discontinuity_test", &steps)?;
    let steps = [(0.0, -1, false), (1.5, 1, false), (2.5, 1, false), (3.5, 1, true)];
    run("discontinuity_lim_test", &steps)?;

    let desc = find("no_discontinuity_test").unwrap();
    assert_eq!(desc.discontinuity_offset, u32::MAX);
    let model = desc.new_model();
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
    for (v, limited) in [(0.0, false), (2.0, true)] {
        sim.next_iter();
        sim.set_voltage("a", v);
        let ret = instance.eval(&model, &mut sim, EvalFlags::ENABLE_LIM);
        assert_eq!(ret.contains(EvalRetFlags::EVAL_RET_FLAG_LIM), limited, "V={v}");
    }
    Ok(())
}

/// The time integral and its initial condition (Verilog-AMS 2023, 4.5.4).
///
/// A simulator may take the integral at the start of a transient from what the
/// module stores (the reactive residual of the implicit equation) when it is
/// evaluated for the initial condition. This must be the integral that the
/// module continues with.
fn idt_initial_condition_test() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module idt_test(in, rst, a, b);
    inout in, rst, a, b;
    electrical in, rst, a, b;
    analog begin
        I(a) <+ idt(V(in), 0.5);
        I(b) <+ idt(V(in), 0.25, V(rst));
    end
endmodule
"#;
    const OUT: [&str; 2] = ["a", "b"];
    const EQ: [&str; 2] = ["implicit_equation_0", "implicit_equation_1"];
    const IC: [f64; 2] = [0.5, 0.25];
    const INTEGRAND: f64 = 2.0;

    let root_file: Utf8PathBuf =
        Utf8PathBuf::try_from(std::env::temp_dir())?.join("openvaf_idt_initial_condition_test.va");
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
        // the outputs and the residuals (resistive, reactive) of the two implicit equations
        let mut eval = |flags: EvalFlags, unknowns: [f64; 2], rst: f64| {
            sim.clear();
            sim.set_voltage("in", INTEGRAND);
            sim.set_voltage("rst", rst);
            for k in 0..2 {
                sim.set_voltage(OUT[k], 0.0);
                sim.set_voltage(EQ[k], unknowns[k]);
            }
            let ret = instance.eval(&model, &mut sim, flags);
            assert!(ret.is_empty(), "compact = {compact}: eval returned {ret:?}");
            instance.load_dae(&model, &mut sim);
            let out = [0, 1].map(|k| sim.read_residual(OUT[k]).0);
            let eq = [0, 1].map(|k| sim.read_residual(EQ[k]));
            let slope = [0, 1].map(|k| sim.read_jacobian(OUT[k], EQ[k]).0);
            (out, eq, slope)
        };
        let close = |x: f64, y: f64| (x - y).abs() < 1e-12;

        // The initial condition: the equations are linear in the unknowns with a slope of one.
        let (_, eq, _) = eval(EvalFlags::ANALYSIS_IC, [0.0; 2], 0.0);
        let start = [0, 1].map(|k| -eq[k].0);
        let (out, at_start, slope) = eval(EvalFlags::ANALYSIS_IC, start, 0.0);
        for k in 0..2 {
            assert!(close(at_start[k].0, 0.0), "compact = {compact}, {}: not solved", EQ[k]);
            assert!(
                close(out[k], IC[k]),
                "compact = {compact}, {}: {} for the initial condition, expected {}",
                OUT[k],
                out[k],
                IC[k]
            );
            assert!(close(slope[k], 1.0), "compact = {compact}, {}: slope {}", OUT[k], slope[k]);
        }

        // The integration starts from the integral stored for the initial condition, and
        // the outputs follow the integral.
        for advance in [0.0, 0.3, 1.7, -2.6] {
            let unknowns = [0, 1].map(|k| start[k] + advance);
            let (out, eq, slope) = eval(EvalFlags::empty(), unknowns, 0.0);
            for k in 0..2 {
                assert!(
                    close(eq[k].0, -INTEGRAND),
                    "compact = {compact}, {} advanced by {advance}: resistive residual {}, \
                     expected the integrand",
                    EQ[k],
                    eq[k].0
                );
                assert!(
                    close(eq[k].1, at_start[k].1 + advance),
                    "compact = {compact}, {} advanced by {advance}: the stored integral is {}, \
                     the initial condition stored {}",
                    EQ[k],
                    eq[k].1,
                    at_start[k].1
                );
                assert!(
                    close(out[k], IC[k] + advance),
                    "compact = {compact}, {} advanced by {advance}: {}, expected {}",
                    OUT[k],
                    out[k],
                    IC[k] + advance
                );
                assert!(
                    close(slope[k], 1.0),
                    "compact = {compact}, {}: slope {}",
                    OUT[k],
                    slope[k]
                );
            }
        }

        // A reset during the integration returns the output to the initial condition and
        // stores what it stored before this change: nothing.
        let advanced = [0, 1].map(|k| start[k] + 1.7);
        let (_, eq, _) = eval(EvalFlags::empty(), advanced, 1.0);
        let mut reset = advanced;
        reset[1] -= eq[1].0;
        let (out, in_reset, _) = eval(EvalFlags::empty(), reset, 1.0);
        assert!(close(in_reset[1].0, 0.0), "compact = {compact}: the reset is not solved");
        assert!(close(out[1], IC[1]), "compact = {compact}: {} during the reset", out[1]);
        assert!(
            in_reset[1].1 == 0.0,
            "compact = {compact}: a reset during the integration stores {}",
            in_reset[1].1
        );
    }
    Ok(())
}

// Enhancement-3: vector ports. A 4-bit DAC with a bus port followed by a scalar port, in
// non-ANSI and ANSI style. The OSDI terminals must be `d[0] d[1] d[2] d[3] out` (simulators
// bind instance terminals by position) and the output must be computed from the right bits.
fn bus_port_dac_test() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const NON_ANSI: &str = r#"`include "disciplines.vams"
module dac4(d, out);
    input [0:3] d;
    output out;
    electrical [0:3] d;
    electrical out;
    parameter real vref = 1.0;
    analog V(out) <+ vref * (V(d[0]) + 2*V(d[1]) + 4*V(d[2]) + 8*V(d[3])) / 16;
endmodule
"#;
    const ANSI: &str = r#"`include "disciplines.vams"
module dac4(input electrical [0:3] d, output electrical out);
    parameter real vref = 1.0;
    analog V(out) <+ vref * (V(d[0]) + 2*V(d[1]) + 4*V(d[2]) + 8*V(d[3])) / 16;
endmodule
"#;
    for (style, src) in [("non_ansi", NON_ANSI), ("ansi", ANSI)] {
        let root_file: Utf8PathBuf = Utf8PathBuf::try_from(std::env::temp_dir())?
            .join(format!("openvaf_bus_port_dac_{style}_test.va"));
        std::fs::write(&root_file, src)?;
        let desc = compile_and_load(&root_file);
        assert_eq!(desc.num_terminals, 5, "{style}");
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        // terminals in port order followed by the internal unknown of the voltage source
        let nodes: Vec<_> = sim.nodes.iter().copied().collect();
        assert_eq!(nodes, ["gnd", "d[0]", "d[1]", "d[2]", "d[3]", "out", "flow(out)"], "{style}");

        // code = 1 + 4 + 8 = 13
        const V_OUT: f64 = 0.25;
        for (bit, v) in ["d[0]", "d[1]", "d[2]", "d[3]"].into_iter().zip([1.0, 0.0, 1.0, 1.0]) {
            sim.set_voltage(bit, v);
        }
        sim.set_voltage("out", V_OUT);
        instance.eval(&model, &mut sim, EvalFlags::empty());
        instance.load_dae(&model, &mut sim);

        assert_approx_eq!(sim.read_residual("flow(out)").0, 13.0 / 16.0 - V_OUT);
        // each bit is read from its own terminal with weight 2^i / 16
        for (i, bit) in ["d[0]", "d[1]", "d[2]", "d[3]"].into_iter().enumerate() {
            assert_eq!(sim.read_residual(bit), (0.0, 0.0), "{style}");
            assert_eq!(
                sim.read_jacobian("flow(out)", bit),
                ((1 << i) as f64 / 16.0, 0.0),
                "{style}: {bit}"
            );
        }
        assert_eq!(sim.read_jacobian("flow(out)", "out"), (-1.0, 0.0), "{style}");
        assert_eq!(sim.read_jacobian("out", "flow(out)"), (1.0, 0.0), "{style}");
    }
    Ok(())
}

// A string variable without an initial value starts as the empty string
// (Verilog-AMS 2023, 3.3: "If an initial value is not specified in the
// declaration, the variable is initialized to "", the empty string").
fn string_variable_default_test() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const SRC: &str = r#"`include "disciplines.vams"
module strvar_unset(a, b);
    inout a, b;
    electrical a, b;
    string s;
    real g;
    analog begin
        g = (s == "") ? 1.0 : 2.0;
        I(a, b) <+ g * V(a, b);
    end
endmodule

module strvar_later(a, b);
    inout a, b;
    electrical a, b;
    string s;
    real g;
    analog begin
        g = (s == "") ? 1.0 : 2.0;
        s = "abc";
        g = g + ((s == "abc") ? 10.0 : 20.0);
        I(a, b) <+ g * V(a, b);
    end
endmodule
"#;
    let root_file: Utf8PathBuf = Utf8PathBuf::try_from(std::env::temp_dir())?
        .join("openvaf_string_variable_default_test.va");
    std::fs::write(&root_file, SRC)?;
    // with and without -s
    for compact in [true, false] {
        let libs = compile_and_load_modules(&root_file, compact);
        assert_eq!(libs.len(), 2);
        for (desc, g) in libs.iter().zip([1.0, 11.0]) {
            let model = desc.new_model();
            model.process_params()?;
            let mut instance = model.new_instance();
            let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
            sim.set_voltage("a", 0.5);
            sim.set_voltage("b", 0.0);
            instance.eval(&model, &mut sim, EvalFlags::empty());
            instance.load_dae(&model, &mut sim);
            assert_approx_eq!(sim.read_residual("a").0, 0.5 * g);
            assert_eq!(sim.read_jacobian("a", "a"), (g, 0.0), "compact = {compact}");
        }
    }
    Ok(())
}

// Hierarchical slices must preserve individual bit identities all the way
// through OSDI code generation, not merely produce syntactically valid text.
fn hierarchy_bus_slices_test() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    const SRC: &str = r#"`include "disciplines.vams"
module weighted(p, out);
    input [0:1] p;
    output out;
    electrical [0:1] p;
    electrical out;
    analog V(out) <+ V(p[0]) + 10 * V(p[1]);
endmodule
module wrapper(a, forward, backward, reverse);
    input [0:3] a;
    output forward, backward, reverse;
    electrical [0:3] a;
    electrical forward, backward, reverse;
    weighted f(a[0:1], forward);
    weighted b(.p(a[2:3]), .out(backward));
    weighted r(a[3:2], reverse);
endmodule
module top(a, forward, backward, reverse);
    input [0:3] a;
    output forward, backward, reverse;
    electrical [0:3] a;
    electrical forward, backward, reverse;
    wrapper w(a, forward, backward, reverse);
endmodule
"#;
    let root_file =
        Utf8PathBuf::try_from(std::env::temp_dir())?.join("openvaf_hierarchy_bus_slices_test.va");
    std::fs::write(&root_file, SRC)?;
    let libs = compile_and_load_modules(&root_file, true);
    let desc = libs.iter().find(|desc| unsafe { load::osdi_str(desc.name) } == "top").unwrap();
    assert_eq!(desc.num_terminals, 7);
    let model = desc.new_model();
    model.process_params()?;
    let mut instance = model.new_instance();
    let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
    for (i, value) in [1.0, 2.0, 3.0, 4.0].into_iter().enumerate() {
        sim.set_voltage(&format!("a[{i}]"), value);
    }
    instance.eval(&model, &mut sim, EvalFlags::empty());
    instance.load_dae(&model, &mut sim);
    for (out, expected, bit0, bit1) in [
        ("forward", 21.0, "a[0]", "a[1]"),
        ("backward", 43.0, "a[2]", "a[3]"),
        ("reverse", 34.0, "a[3]", "a[2]"),
    ] {
        let row = format!("flow({out})");
        assert_approx_eq!(sim.read_residual(&row).0, expected);
        assert_eq!(sim.read_jacobian(&row, bit0), (1.0, 0.0));
        assert_eq!(sim.read_jacobian(&row, bit1), (10.0, 0.0));
    }
    Ok(())
}

fn hierarchy_variable_width_slices_test() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }
    for width in [1, 3, 7, 17] {
        let terms: Vec<_> = (0..width).map(|i| format!("{} * V(p[{}])", i + 1, 8 + i)).collect();
        let src = format!(
            r#"`include "disciplines.vams"
module weighted(p, out);
    input [8:{}] p;
    output out;
    electrical [8:{}] p;
    electrical out;
    analog V(out) <+ {};
endmodule
module top(a, out);
    input [0:31] a;
    output out;
    electrical [0:31] a;
    electrical out;
    weighted w(.p(a[4:{}]), .out(out));
endmodule
"#,
            8 + width - 1,
            8 + width - 1,
            terms.join(" + "),
            4 + width - 1
        );
        let root_file = Utf8PathBuf::try_from(std::env::temp_dir())?
            .join(format!("openvaf_hierarchy_slice_width_{width}_test.va"));
        std::fs::write(&root_file, src)?;
        let libs = compile_and_load_modules(&root_file, true);
        let desc = libs.iter().find(|desc| unsafe { load::osdi_str(desc.name) } == "top").unwrap();
        assert_eq!(desc.num_terminals, 33);
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        for i in 0..32 {
            sim.set_voltage(&format!("a[{i}]"), (i + 1) as f64);
        }
        instance.eval(&model, &mut sim, EvalFlags::empty());
        instance.load_dae(&model, &mut sim);
        // Child p[8+i] must read parent a[4+i], whose voltage is 5+i.
        let expected: f64 = (0..width).map(|i| ((i + 1) * (i + 5)) as f64).sum();
        assert_approx_eq!(sim.read_residual("flow(out)").0, expected);
        for i in 0..width {
            assert_eq!(
                sim.read_jacobian("flow(out)", &format!("a[{}]", 4 + i)),
                ((i + 1) as f64, 0.0)
            );
        }
    }
    Ok(())
}

/// The values of a string parameter are given by a list, `from '{"a", "b"}` or
/// `exclude '{"a", "b"}` (Verilog-AMS 2023, 3.4.2). Every string of the list counts.
fn string_param_range_test() -> Result<()> {
    let src = r#"`include "disciplines.vams"
module string_range(p, n);
    inout p, n;
    electrical p, n;
    parameter string one = "only" from '{ "only" };
    parameter string from3 = "aa" from '{ "aa", "bb", "cc" };
    parameter string excl2 = "zz" exclude '{ "aa", "bb" };
    parameter string both = "aa" from '{ "aa", "bb", "cc" } exclude '{ "bb" };
    analog I(p, n) <+ 1e-3 * V(p, n);
endmodule
"#;
    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    let cases: [(&str, &'static std::ffi::CStr, bool); 13] = [
        ("one", c"only", true),
        ("one", c"other", false),
        ("from3", c"aa", true),
        ("from3", c"bb", true),
        ("from3", c"cc", true),
        ("from3", c"dd", false),
        ("excl2", c"aa", false),
        ("excl2", c"bb", false),
        ("excl2", c"cc", true),
        ("both", c"aa", true),
        ("both", c"bb", false),
        ("both", c"cc", true),
        ("both", c"dd", false),
    ];
    for compact in [true, false] {
        // A file of its own for each pass: a library loaded from the same path again is the
        // one already loaded.
        let root_file =
            tmp_dir.join(format!("openvaf_string_param_range_compact_{compact}_test.va"));
        std::fs::write(&root_file, src)?;
        let desc = &compile_and_load_modules(&root_file, compact)[0];
        for (name, val, allowed) in cases {
            let model = desc.new_model();
            model.set_str_param(desc.param_id(name), val);
            let res = model.process_params();
            assert_eq!(
                res.is_ok(),
                allowed,
                "{name} = {val:?} (compact: {compact}) is {}: {res:?}",
                if allowed { "allowed" } else { "not allowed" }
            );
        }
    }
    Ok(())
}

/// A function that passes the type check and that cannot be compiled into
/// equations ends the compilation with an error, with and without -s.
fn unsupported_in_equations_test() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    const CALLS: [&str; 4] = [
        r#"V(a, b) <+ ac_stim("ac", 2.0, 0.5);"#,
        r#"x = ac_stim();"#,
        r#"I(a, b) <+ noise_table({1, 2, 10, 3}, "n");"#,
        r#"I(a, b) <+ noise_table_log({1, 2, 10, 3}, "n");"#,
    ];
    for (k, call) in CALLS.iter().enumerate() {
        let src = format!(
            "`include \"disciplines.vams\"\nmodule test(a, b);\n    inout a, b;\n    \
             electrical a, b;\n    real x;\n    analog begin\n        x = 0.0;\n        \
             {call}\n        I(a, b) <+ (1e-3 + x) * V(a, b);\n    end\nendmodule\n"
        );
        let root_file: Utf8PathBuf = Utf8PathBuf::try_from(std::env::temp_dir())?
            .join(format!("openvaf_unsupported_in_equations_test_{k}.va"));
        std::fs::write(&root_file, src)?;
        for compact in [true, false] {
            assert!(!compiles(&root_file, compact), "compact = {compact}: {call} compiled");
        }
    }
    Ok(())
}

harness! {
    // TODO: run this in CI, somehow this test is flakey tough regarding the linker invocation (and really slow)
    Test::from_dir("integration", &integration_test, &ignore_dev_tests, &project_root().join("integration_tests")),
    // VACASK basic device models
    Test::from_dir_filtered("vacask", &vacask_test, &is_va_file, &ignore_dev_tests, &vacask_devices()),
    // VACASK SPICE models
    Test::from_dir_filtered("vacask_spice", &vacask_spice_test, &is_va_file, &ignore_dev_tests, &vacask_devices().join("spice")),
    // VACASK simplified SPICE models
    Test::from_dir_filtered("vacask_spice_sn", &vacask_spice_sn_test, &is_va_file, &ignore_dev_tests, &vacask_devices().join("spice/sn")),
    [
        Test::new("$limit", &test_limit),
        Test::new("noise", &test_noise),
        Test::new("absdelay_maxdelay_offset", &absdelay_maxdelay_offset_test),
        Test::new("string_param_range", &string_param_range_test),
        Test::new("unsupported_in_equations", &unsupported_in_equations_test),
        Test::new("indirect_opamp", &indirect_opamp_test),
        Test::new("step_events", &step_events_test),
        Test::new("ceil_hypot", &math::ceil_hypot),
        Test::new("clog2", &math::clog2),
        Test::new("expm1_ln1p", &math::expm1_ln1p),
        Test::new("atan2_derivative", &math::atan2_derivative),
        Test::new("real_modulus_derivative", &math::real_modulus_derivative),
        Test::new("bitwise_negation", &math::bitwise_negation),
        Test::new("shift_right_constant", &math::shift_right_constant),
        Test::new("shift_out_of_range", &math::shift_out_of_range),
        Test::new("ddt_value_used_twice", &ddt::value_used_twice),
        Test::new("slew", &slew_test),
        Test::new("last_crossing", &last_crossing_test),
        Test::new("transition", &transition_test),
        Test::new("discontinuity", &discontinuity_test),
        Test::new("idt_initial_condition", &idt_initial_condition_test),
        Test::new("display_formats", &display::formats),
        Test::new("natures", &natures::tables_test),
        Test::new("random", &random::generators),
        Test::new("random_errors", &random::errors),
        Test::new("random_zero_voltage", &random::zero_voltage),
        Test::new("random_ieee1364", &random::ieee1364),
        Test::new("random_dist_uniform", &random::dist_uniform),
        Test::new("random_dist_normal", &random::dist_normal),
        Test::new("random_dist_other", &random::dist_other),
        Test::new("random_rdist_uniform", &random::rdist_uniform),
        Test::new("random_rdist_normal", &random::rdist_normal),
        Test::new("random_rdist_other", &random::rdist_other),
        Test::new("bus_port_dac", &bus_port_dac_test),
        Test::new("string_variable_default", &string_variable_default_test),
        Test::new("hierarchy_bus_slices", &hierarchy_bus_slices_test),
        Test::new("hierarchy_variable_width_slices", &hierarchy_variable_width_slices_test),
        Test::new("jacobian_const", &jacobian_const::flags_test),
        Test::new("small_signal_flow_from_another_node", &small_signal::flow_from_another_node),
        Test::new("laplace_nd", &laplace::nd),
        Test::new("laplace_nd_array_vars", &laplace::nd_array_vars),
        Test::new("laplace_nd_int_coeffs", &laplace::nd_int_coeffs),
        Test::new("laplace_zp_int_roots", &laplace::zp_int_roots),
        Test::new("laplace_zp_real", &laplace::zp_real),
        Test::new("laplace_zp_complex", &laplace::zp_complex),
        Test::new("laplace_zp_origin_zero", &laplace::zp_origin_zero),
        Test::new("laplace_np", &laplace::np),
        Test::new("laplace_zd", &laplace::zd),
        Test::new("laplace_zp_param_roots", &laplace::zp_param_roots),
        Test::new("laplace_zp_param_origin", &laplace::zp_param_origin),
        Test::new("laplace_nd_more_zeros", &laplace::nd_more_zeros),
        Test::new("laplace_nd_more_zeros_2", &laplace::nd_more_zeros_2),
        Test::new("laplace_zd_no_poles", &laplace::zd_no_poles),
        Test::new("laplace_nd_zero_top", &laplace::nd_zero_top),
        Test::new("laplace_nd_zero_top_den", &laplace::nd_zero_top_den)
        // Disabled until the enhancement in brackets fixes the bug it exposes:
        // the null argument `laplace_zp(x, , p)` is a syntax error (E453)
        // Test::new("laplace_zp_null_zeros", &laplace::zp_null_zeros)
    ]
}

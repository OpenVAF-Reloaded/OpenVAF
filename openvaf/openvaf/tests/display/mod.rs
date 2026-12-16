//! The display tasks: the messages a module passes to the log function of the simulator.
//!
//! [`formats`] evaluates one module on the mock simulator and compares every message with the
//! text the format specifications of the LRM (Verilog-AMS 2023, 9.4.3) ask for.

use camino::Utf8PathBuf;
use mini_harness::Result;

use crate::compile_and_load_modules;
use crate::load::{osdi_str, record_log, take_log, EvalFlags, LOG_LVL_DISPLAY};

const FORMATS_SRC: &str = r#"`include "disciplines.vams"
module display_formats(in, out);
    inout in, out;
    electrical in, out;
    parameter integer n = 5;
    parameter string tag = "abc";
    integer k;
    analog begin
        // arguments that depend on parameters only
        $strobe("p: %b %B %h %H %o %d %c %s %% %m", n, 9, 255, 255, 8, -3, 65, tag);
        // arguments that depend on a voltage
        k = (V(in) > 0.5) ? 6 : 0;
        $strobe("v: %b|%b|%b|%d", k, k + 1, -k - 1, k);
        $strobe("r: %g %.3f %e", V(in), V(in), V(in));
        // engineering notation: no scale factor for 0 and 1 to 999, T above, a below
        $strobe("e: %r|%r|%r|%r|%r|%r|%r|%r|%r|%r|%.2r",
                0.0, 1.0, 999.0, 1e3, 4.7e-3, -2e-3, 1e-10, 3.3e12, 5e15, 1e-23, 4.7e3);
        $strobe("w: %r|%.3r", V(in) * 1e-6, -V(in));
        $strobe("no arguments");
        I(out) <+ V(in);
    end
endmodule
"#;

/// The integer formats, with `%b` among other arguments, for 0 and for a negative value, and
/// the engineering notation `%r` across and beyond the range of its scale factors
pub fn formats() -> Result<()> {
    if stdx::IS_CI && cfg!(windows) {
        return Ok(());
    }

    let tmp_dir = Utf8PathBuf::try_from(std::env::temp_dir())?;
    for compact in [false, true] {
        let root_file = tmp_dir.join(format!("openvaf_display_formats_{compact}_test.va"));
        std::fs::write(&root_file, FORMATS_SRC)?;
        let libs = compile_and_load_modules(&root_file, compact);
        let desc = &libs[0];
        assert_eq!(unsafe { osdi_str(desc.name) }, "display_formats");

        // the messages of the setup of the instance and of two evaluations
        record_log();
        let model = desc.new_model();
        model.process_params()?;
        let mut instance = model.new_instance();
        let mut sim = instance.mock_simulation(&model, desc.num_terminals, 300.0)?;
        for vin in [0.25, 0.75] {
            sim.set_voltage("in", vin);
            sim.clear();
            let ret = instance.eval(&model, &mut sim, EvalFlags::ANALYSIS_TRAN);
            assert!(ret.is_empty(), "compact={compact}: eval returned {ret:?}");
        }
        let log = take_log();
        assert!(log.iter().all(|msg| msg.lvl == LOG_LVL_DISPLAY), "compact={compact}: {log:?}");

        let all_ones = "1".repeat(32);
        let expected = [
            // %b prints no leading zeros, 0 is "0"
            "p: 101 1001 ff FF 10 -3 A abc % display_formats\n".to_owned(),
            format!("v: 0|1|{all_ones}|0\n"),
            format!("v: 110|111|{}001|6\n", "1".repeat(29)),
            "r: 0.25 0.250 2.500000e-01\n".to_owned(),
            "r: 0.75 0.750 7.500000e-01\n".to_owned(),
            // %r is %f of the scaled value followed by the scale factor (a space for none)
            concat!(
                "e: 0.000000 |1.000000 |999.000000 |1.000000k|4.700000m|-2.000000m|",
                "100.000000p|3.300000T|5000.000000T|0.000010a|4.70k\n"
            )
            .to_owned(),
            "w: 250.000000n|-250.000m\n".to_owned(),
            "w: 750.000000n|-750.000m\n".to_owned(),
            "no arguments\n".to_owned(),
        ];
        for msg in &expected {
            assert!(
                log.iter().any(|logged| &logged.msg == msg),
                "compact={compact}: no message {msg:?} among {log:#?}"
            );
        }
        // nothing but these texts (a message may come once per evaluation)
        for logged in &log {
            assert!(expected.contains(&logged.msg), "compact={compact}: unexpected {logged:?}");
        }
    }
    Ok(())
}

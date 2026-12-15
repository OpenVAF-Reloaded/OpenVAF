//! Tests of the function builder.

use lasso::Rodeo;
use mir::builder::InstBuilder;
use mir::{Function, Inst, InstructionData, SourceLoc, Value, ValueDef};

use crate::{FunctionBuilder, FunctionBuilderContext, Place, RetBuilder};

/// The function that `body` builds, and what `body` returns.
fn build<T>(body: impl FnOnce(&mut FunctionBuilder) -> T) -> (Function, T) {
    let mut func = Function::default();
    let mut literals = Rodeo::new();
    let mut ctx = FunctionBuilderContext::new();
    let mut builder = FunctionBuilder::new(&mut func, &mut literals, &mut ctx, false);
    let res = body(&mut builder);
    builder.ins().ret();
    builder.finalize();
    (func, res)
}

/// Assigns to `var` the negative of what it is at the current position.
fn negate(builder: &mut FunctionBuilder, var: Place) -> Value {
    let val = builder.use_var(var);
    let val = builder.ins().fneg(val);
    builder.def_var(var, val);
    val
}

/// The instruction that defines `val`.
fn def(func: &Function, val: Value) -> Inst {
    match func.dfg.value_def(val) {
        ValueDef::Result(inst, _) => inst,
        _ => unreachable!("an instruction defines it"),
    }
}

/// The source location that is recorded for `inst`: 0 if none is.
fn loc(func: &Function, inst: Inst) -> i32 {
    func.srclocs.get(inst).map_or(0, |loc| loc.0)
}

/// The source location of an instruction is the one that was set when it was built, also
/// behind an instruction that the builder inserted by itself.
///
/// Reading a variable behind a conditional statement that assigns it inserts a phi. That
/// has no source location. The locations were appended to a list, one for each
/// instruction that was built, and read by the number of the instruction: behind the
/// first phi each one was found at the instruction in front of its own, behind the second
/// two in front, and the last ones had none.
#[test]
fn source_locations_stay_with_their_instructions() {
    let x = Place::from(0u32);
    let (func, (branch, in_then, first, second)) = build(|b| {
        let cond = b.make_param(0u32.into());
        let x0 = b.make_param(1u32.into());
        b.def_var(x, x0);
        b.set_srcloc(SourceLoc::new(11));
        let entry = b.current_block();
        let mut in_then = None;
        b.make_cond(cond, |b, then| {
            if then {
                b.set_srcloc(SourceLoc::new(12));
                in_then = Some(negate(b, x));
            }
        });
        // x is a phi here
        b.set_srcloc(SourceLoc::new(13));
        let first = negate(b, x);
        b.set_srcloc(SourceLoc::new(14));
        let second = negate(b, x);
        (entry, in_then.unwrap(), first, second)
    });
    let phi = def(&func, func.dfg.instr_args(def(&func, first))[0]);
    assert!(matches!(func.dfg.insts[phi], InstructionData::PhiNode(_)));
    let branch = func.layout.last_inst(branch).unwrap();
    let ret = func.layout.last_inst(func.layout.inst_block(def(&func, second)).unwrap()).unwrap();

    assert_eq!(loc(&func, branch), 11);
    assert_eq!(loc(&func, def(&func, in_then)), 12);
    assert_eq!(loc(&func, phi), 0);
    assert_eq!(loc(&func, def(&func, first)), 13);
    assert_eq!(loc(&func, def(&func, second)), 14);
    assert_eq!(loc(&func, ret), 14);
}

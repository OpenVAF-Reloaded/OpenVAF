use hir::builtin::{
    FLICKER_NOISE_NAME, NOISE_TABLE_FILE_NAME, NOISE_TABLE_INLINE_NAME, WHITE_NOISE_NAME,
};
use hir::signatures::{
    ABSDELAY_MAX, ABS_INT, ABS_REAL, BOOL_EQ, DDX_POT, IDTMOD_IC, IDTMOD_IC_MODULUS,
    IDTMOD_IC_MODULUS_OFFSET, IDTMOD_IC_MODULUS_OFFSET_NATURE, IDTMOD_IC_MODULUS_OFFSET_TOL,
    IDTMOD_NO_IC, IDT_IC, IDT_IC_ASSERT, IDT_IC_ASSERT_NATURE, IDT_IC_ASSERT_TOL, IDT_NO_IC,
    INT_EQ, INT_OP, LIMIT_BUILTIN_FUNCTION, MAX_INT, MAX_REAL, NATURE_ACCESS_BRANCH,
    NATURE_ACCESS_NODES, NATURE_ACCESS_NODE_GND, NATURE_ACCESS_PORT_FLOW, REAL_EQ, REAL_OP,
    SIMPARAM_DEFAULT, SIMPARAM_NO_DEFAULT, STR_EQ,
};
use hir::{
    Body, BuiltIn, Expr, ExprId, Literal, /*ParamSysFun,*/ RandomForm, Ref, ResolvedFun, Type,
};
use mir::builder::InstBuilder;
use mir::{Opcode, Value, FALSE, F_ONE, F_ZERO, GRAVESTONE, INFINITY, TRUE, ZERO};
use stdx::iter::zip;
use syntax::ast::{BinaryOp, UnaryOp};

use crate::body::BodyLoweringCtx;
use crate::ctx::LoweringCtx;
use crate::fmt::DisplayKind;
use crate::{
    CallBackKind, CrossingSlot, CurrentKind, HiddenStateKey, IdtKind, ImplicitEquationKind,
    NoiseTable, ParamKind, PlaceKind, RandomGen, RetFlag, TransitionSlot,
};

impl BodyLoweringCtx<'_, '_, '_> {
    pub fn lower_expr(&mut self, expr: ExprId) -> Value {
        let old_loc = self.ctx.get_srcloc();
        self.ctx.set_srcloc(mir::SourceLoc::new(u32::from(expr) as i32 + 1));

        let mut res = match self.body.get_expr(expr) {
            Expr::Read(Ref::Variable(var)) => self.ctx.read_variable(var),
            Expr::Read(Ref::ParamSysFun(param)) => {
                self.ctx.use_param(ParamKind::ParamSysFun(param))
            }
            Expr::Read(Ref::Parameter(param)) => self.ctx.use_param(ParamKind::Param(param)),
            Expr::Read(Ref::FunctionReturn(fun)) => {
                self.ctx.use_place(PlaceKind::FunctionReturn(fun))
            }
            Expr::Read(Ref::FunctionArg(fun)) => self.ctx.use_place(PlaceKind::FunctionArg(fun)),
            Expr::Read(Ref::NatureAttr(attr)) => self.lower_body(attr.value(self.ctx.db), 0),
            Expr::BinaryOp { lhs, rhs, op } => self.lower_bin_op(expr, lhs, rhs, op),
            Expr::UnaryOp { expr: arg, op } => self.lower_unary_op(expr, arg, op),
            Expr::Select { cond, then_val, else_val } => {
                let cond = self.lower_expr(cond);
                let (then_src, else_src) = self.lower_cond_with(cond, |mut ctx, then| {
                    let expr = if then { then_val } else { else_val };
                    ctx.lower_expr(expr)
                });

                self.ctx.ins().phi(&[then_src, else_src])
            }
            Expr::Call { args, fun } => match fun {
                ResolvedFun::User { func, limit } => self.lower_user_fun(func, limit, args),
                ResolvedFun::BuiltIn(builtin) => self.lower_builtin(expr, builtin, args),
            },
            Expr::Array(vals) => self.lower_array(expr, vals),
            Expr::Literal(lit) => match *lit {
                Literal::String(ref str) => self.ctx.sconst(str),
                Literal::Int(val) => self.ctx.iconst(val),
                Literal::Float(val) => self.ctx.fconst(val.into()),
                Literal::Inf => {
                    self.ctx.set_srcloc(old_loc);
                    match self.body.expr_type(expr) {
                        Type::Real => return INFINITY,
                        Type::Integer => return self.ctx.iconst(i32::MAX),
                        _ => unreachable!(),
                    }
                }
            },
        };

        if let Some((src, dst)) = self.body.needs_cast(expr) {
            res = self.ctx.insert_cast(res, &src, dst)
        };
        self.ctx.set_srcloc(old_loc);
        res
    }

    fn lower_unary_op(&mut self, expr: ExprId, arg: ExprId, op: UnaryOp) -> Value {
        let is_inf = self.body.as_literal(arg) == Some(&Literal::Inf);
        let arg_ = self.lower_expr(arg);
        match op {
            UnaryOp::BitNegate => self.ctx.ins().inot(arg_),
            UnaryOp::Not => self.ctx.ins().bnot(arg_),
            UnaryOp::Neg => {
                // Special case INFINITY
                if is_inf {
                    match self.body.expr_type(arg) {
                        Type::Real => return self.ctx.fconst(f64::NEG_INFINITY),
                        Type::Integer => return self.ctx.iconst(i32::MIN),
                        ty => unreachable!("{ty:?}"),
                    }
                }
                match self.body.get_call_signature(expr) {
                    REAL_OP => self.ctx.ins().fneg(arg_),
                    INT_OP => self.ctx.ins().ineg(arg_),
                    _ => unreachable!(),
                }
            }
            UnaryOp::Identity => arg_,
        }
    }

    fn lower_array(&mut self, _expr: ExprId, _args: &[ExprId]) -> Value {
        todo!("arrays")
    }
    fn lower_bin_op(&mut self, expr: ExprId, lhs: ExprId, rhs: ExprId, op: BinaryOp) -> Value {
        let signature = self.body.get_call_signature(expr);
        let op = match op {
            BinaryOp::BooleanOr => {
                // lhs || rhs if lhs { true } else { rhs }
                return self.lower_select(lhs, |_| TRUE, |mut s| s.lower_expr(rhs));
            }

            BinaryOp::BooleanAnd => {
                // lhs && rhs if lhs { rhs } else { false }
                return self.lower_select(lhs, |mut s| s.lower_expr(rhs), |_| FALSE);
            }

            BinaryOp::EqualityTest => match_signature! {
                signature:
                    BOOL_EQ => Opcode::Beq,
                    INT_EQ  => Opcode::Ieq,
                    REAL_EQ => Opcode::Feq,
                    STR_EQ  => Opcode::Seq
            },
            BinaryOp::NegatedEqualityTest => match_signature! {
                signature:
                    BOOL_EQ => Opcode::Bne,
                    INT_EQ  => Opcode::Ine,
                    REAL_EQ => Opcode::Fne,
                    STR_EQ  => Opcode::Sne
            },
            BinaryOp::GreaterEqualTest => {
                match_signature!(signature: INT_OP => Opcode::Ige, REAL_OP => Opcode::Fge)
            }
            BinaryOp::GreaterTest => {
                match_signature!(signature: INT_OP => Opcode::Igt, REAL_OP => Opcode::Fgt)
            }
            BinaryOp::LesserEqualTest => {
                match_signature!(signature: INT_OP => Opcode::Ile, REAL_OP => Opcode::Fle)
            }
            BinaryOp::LesserTest => {
                match_signature!(signature: INT_OP => Opcode::Ilt, REAL_OP => Opcode::Flt)
            }
            BinaryOp::Addition => {
                match_signature!(signature: INT_OP => Opcode::Iadd, REAL_OP => Opcode::Fadd)
            }
            BinaryOp::Subtraction => {
                match_signature!(signature: INT_OP => Opcode::Isub, REAL_OP => Opcode::Fsub)
            }
            BinaryOp::Multiplication => {
                match_signature!(signature: INT_OP => Opcode::Imul, REAL_OP => Opcode::Fmul)
            }
            BinaryOp::Division => {
                match_signature!(signature: INT_OP => Opcode::Idiv, REAL_OP => Opcode::Fdiv)
            }
            BinaryOp::Remainder => {
                match_signature!(signature: INT_OP => Opcode::Irem, REAL_OP => Opcode::Frem)
            }
            BinaryOp::Power => Opcode::Pow,

            BinaryOp::LeftShift => Opcode::Ishl,
            BinaryOp::RightShift => Opcode::Ishr,

            BinaryOp::BitwiseXor => Opcode::Ixor,
            BinaryOp::BitwiseEq => {
                let lhs = self.lower_expr(lhs);
                let rhs = self.lower_expr(rhs);
                let res = self.ctx.ins().ixor(lhs, rhs);
                return self.ctx.ins().inot(res);
            }
            BinaryOp::BitwiseOr => Opcode::Ior,
            BinaryOp::BitwiseAnd => Opcode::Iand,
        };

        let lhs_ = self.lower_expr(lhs);
        let rhs_ = self.lower_expr(rhs);
        self.ctx.ins().binary1(op, lhs_, rhs_)
    }

    fn lower_user_fun(&mut self, fun: hir::Function, lim: bool, args: &[ExprId]) -> Value {
        if lim {
            if self.ctx.no_equations {
                return self.lower_expr(args[0]);
            }
            let new_val = self.lower_expr(args[0]);
            let state = self.ctx.start_limit(new_val);
            let old_val = self.ctx.use_param(ParamKind::PrevState(state));
            let enable_lim = self.ctx.use_param(ParamKind::EnableLim);
            let res = self.lower_select_with(
                enable_lim,
                |mut cx| {
                    cx.ctx.def_place(PlaceKind::FunctionArg(fun.arg(0, self.ctx.db)), new_val);
                    cx.ctx.def_place(PlaceKind::FunctionArg(fun.arg(1, self.ctx.db)), old_val);
                    cx.lower_user_fun_impl(fun, args, true)
                },
                |_| new_val,
            );

            self.ctx.finish_limit(state, res)
        } else {
            self.lower_user_fun_impl(fun, args, false)
        }
    }

    fn lower_user_fun_impl(
        &mut self,
        fun: hir::Function,
        args: &[ExprId],
        inside_lim: bool,
    ) -> Value {
        // FIXME proper path for functions
        let mut path = self.path.to_owned();
        path.push_str(&fun.name(self.ctx.db));

        let mut args = zip(fun.args(self.ctx.db), args);
        // skip the first two arguments
        if inside_lim {
            args.next();
            args.next();
        }
        // The arguments of a function are the same places for every call of it, and an
        // argument can hold a call of the same function: the values of these arguments are
        // computed before the first of them is put in its place.
        let mut inits = Vec::new();
        for (arg, expr) in args.clone() {
            let init = if arg.is_input(self.ctx.db) {
                self.lower_expr(*expr)
            } else {
                match &arg.ty(self.ctx.db) {
                    Type::Real => F_ZERO,
                    Type::Integer => ZERO,
                    ty => unreachable!("invalid function arg type {:?}", ty),
                }
            };

            inits.push((arg, init));
        }
        for (arg, init) in inits {
            self.ctx.def_place(PlaceKind::FunctionArg(arg), init);
        }

        let init = match &fun.return_ty(self.ctx.db) {
            Type::Real => F_ZERO,
            Type::Integer => ZERO,
            ty => unreachable!("invalid function return type {:?}", ty),
        };
        self.ctx.def_place(PlaceKind::FunctionReturn(fun), init);

        let body = fun.body(self.ctx.db);
        BodyLoweringCtx { body: body.borrow(), path: self.path, ctx: self.ctx }.lower_entry_stmts();

        // write outputs back to original (including possibly required cast)
        for (arg, &expr) in args {
            if arg.is_output(self.ctx.db) {
                let mut val = self.ctx.use_place(PlaceKind::FunctionArg(arg));
                // casting in reverse here since we write back
                if let Some((dst, src)) = self.body.needs_cast(expr) {
                    val = self.ctx.insert_cast(val, src, &dst)
                }
                let dst = self.body.get_expr(expr).as_assignment_lhs();
                self.ctx.def_place(dst.into(), val);
            }
        }

        self.ctx.use_place(PlaceKind::FunctionReturn(fun))
    }

    fn lower_builtin(&mut self, expr: ExprId, builtin: BuiltIn, args: &[ExprId]) -> Value {
        let signature = self.body.get_call_signature(expr);
        match builtin {
            BuiltIn::abs => {
                let (negate, comparison, zero) = match_signature!(signature:
                    ABS_REAL => (Opcode::Fneg, Opcode::Flt,  F_ZERO),
                    ABS_INT => (Opcode::Ineg, Opcode::Ilt, ZERO)
                );
                let val = self.lower_expr(args[0]);
                let (inst, dfg) = self.ctx.ins().binary(comparison, val, zero);
                let cond = dfg.first_result(inst);

                self.lower_select_with(
                    cond,
                    |sel| {
                        let (inst, dfg) = sel.ctx.ins().unary(negate, val);
                        dfg.first_result(inst)
                    },
                    |_| val,
                )
            }
            BuiltIn::acos => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().acos(arg0)
            }
            BuiltIn::acosh => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().acosh(arg0)
            }
            BuiltIn::asin => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().asin(arg0)
            }
            BuiltIn::asinh => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().asinh(arg0)
            }
            BuiltIn::atan => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().atan(arg0)
            }
            BuiltIn::atan2 => {
                let arg0 = self.lower_expr(args[0]);
                let arg1 = self.lower_expr(args[1]);
                self.ctx.ins().atan2(arg0, arg1)
            }
            BuiltIn::atanh => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().atanh(arg0)
            }
            BuiltIn::cos => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().cos(arg0)
            }
            BuiltIn::cosh => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().cosh(arg0)
            }
            // TODO implement limexp properly
            BuiltIn::exp => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().exp(arg0)
            }
            BuiltIn::expm1 => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().expm1(arg0)
            }

            BuiltIn::limexp => {
                let arg0 = self.lower_expr(args[0]);
                // let (state, store) = self.stateful_callback(CallBackKind::StoreState);
                let cut_off = self.ctx.fconst(1e30f64.ln());
                let off = self.ctx.fconst(1e30f64);

                // let change = self.ctx.ins().fsub(arg0, state);
                let linearize = self.ctx.ins().fgt(arg0, cut_off);
                self.ctx.make_select(linearize, |func, linearize| {
                    if linearize {
                        let delta = func.ins().fsub(arg0, cut_off);
                        let lin = func.ins().fmul(off, delta);
                        func.ins().fadd(off, lin)
                    } else {
                        func.ins().exp(arg0)
                    }
                })
            }
            BuiltIn::floor => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().floor(arg0)
            }
            BuiltIn::hypot => {
                let arg0 = self.lower_expr(args[0]);
                let arg1 = self.lower_expr(args[1]);
                self.ctx.ins().hypot(arg0, arg1)
            }
            BuiltIn::ln => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().ln(arg0)
            }
            BuiltIn::ln1p => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().ln1p(arg0)
            }
            BuiltIn::sin => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().sin(arg0)
            }
            BuiltIn::sinh => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().sinh(arg0)
            }
            BuiltIn::sqrt => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().sqrt(arg0)
            }
            BuiltIn::tan => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().tan(arg0)
            }
            BuiltIn::tanh => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().tanh(arg0)
            }
            BuiltIn::clog2 => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().clog2(arg0)
            }
            BuiltIn::log10 | BuiltIn::log => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().log(arg0)
            }
            BuiltIn::ceil => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.ins().ceil(arg0)
            }

            BuiltIn::max => {
                let comparison = match_signature!(signature: MAX_REAL => InstBuilder::fgt, MAX_INT => InstBuilder::igt);
                let arg0 = self.lower_expr(args[0]);
                let arg1 = self.lower_expr(args[1]);
                let cond = comparison(self.ctx.ins(), arg0, arg1);
                self.lower_select_with(cond, |_| arg0, |_| arg1)
            }
            BuiltIn::min => {
                let comparison = match_signature!(signature: MAX_REAL => InstBuilder::flt, MAX_INT => InstBuilder::ilt);
                let arg0 = self.lower_expr(args[0]);
                let arg1 = self.lower_expr(args[1]);
                let cond = comparison(self.ctx.ins(), arg0, arg1);
                self.lower_select_with(cond, |_| arg0, |_| arg1)
            }
            BuiltIn::pow => {
                let arg0 = self.lower_expr(args[0]);
                let arg1 = self.lower_expr(args[1]);
                self.ctx.ins().pow(arg0, arg1)
            }

            BuiltIn::write => {
                self.ins_display(DisplayKind::Display, false, args);
                GRAVESTONE
            }
            BuiltIn::display | BuiltIn::strobe | BuiltIn::monitor => {
                self.ins_display(DisplayKind::Display, true, args);
                GRAVESTONE
            }
            BuiltIn::debug => {
                self.ins_display(DisplayKind::Debug, true, args);
                GRAVESTONE
            }

            BuiltIn::warning => {
                self.ins_display(DisplayKind::Warn, true, args);
                GRAVESTONE
            }
            BuiltIn::error => {
                self.ins_display(DisplayKind::Error, true, args);
                GRAVESTONE
            }
            BuiltIn::info => {
                self.ins_display(DisplayKind::Info, true, args);
                GRAVESTONE
            }

            BuiltIn::fatal => {
                self.ins_display(DisplayKind::Fatal, true, args);
                // Fatal code is 0 (used for translation MIR->IR)
                let call_args = vec![];
                self.ctx.call(CallBackKind::SetRetFlag(RetFlag::Abort), &call_args);
                self.ctx.ins().exit();

                // Create unreachable block for the remainder of iftrue (after $fatal).
                // Seal it (it is the replacement of the original iftrue block).
                // Because it has no incoming edges it will be removed from MIR.
                let unreachable_bb = self.ctx.create_block();
                self.ctx.switch_to_block(unreachable_bb);
                self.ctx.seal_block(unreachable_bb);

                GRAVESTONE
            }
            BuiltIn::analysis => {
                let arg = self.lower_expr(args[0]);
                self.ctx.call1(CallBackKind::Analysis, &[arg])
            }

            BuiltIn::noise_table
            | BuiltIn::noise_table_log
            | BuiltIn::white_noise
            | BuiltIn::ac_stim
            | BuiltIn::flicker_noise
                if self.ctx.no_equations =>
            {
                F_ZERO
            }

            BuiltIn::white_noise => {
                // we create a dedicated callback for each noise source
                // by giving every source a unique index. Kind of ineffcient
                // but necessary to avoid accidental correlation/opimization
                // (for example white_noise(x) - white_noise(x) is not zero)
                let idx = self.ctx.num_noise_sources;
                self.ctx.num_noise_sources += 1;
                let name = if signature == WHITE_NOISE_NAME {
                    let name = self.body.as_literal(args[1]).unwrap().unwrap_str();
                    self.ctx.func.interner.get_or_intern(name)
                } else {
                    let name = format!("unnamed{idx}");
                    self.ctx.func.interner.get_or_intern(name)
                };
                let pwr = self.lower_expr(args[0]);
                self.ctx.call1(CallBackKind::WhiteNoise { name, idx }, &[pwr])
            }
            BuiltIn::flicker_noise => {
                // see above
                let idx = self.ctx.num_noise_sources;
                self.ctx.num_noise_sources += 1;
                let name = if signature == FLICKER_NOISE_NAME {
                    let name = self.body.as_literal(args[2]).unwrap().unwrap_str();
                    self.ctx.func.interner.get_or_intern(name)
                } else {
                    let name = format!("unnamed{idx}");
                    self.ctx.func.interner.get_or_intern(name)
                };
                let pwr = self.lower_expr(args[0]);
                let exp = self.lower_expr(args[1]);
                self.ctx.call1(CallBackKind::FlickerNoise { name, idx }, &[pwr, exp])
            }
            BuiltIn::noise_table | BuiltIn::noise_table_log => {
                // see above
                let idx = self.ctx.num_noise_sources;
                self.ctx.num_noise_sources += 1;
                let name = if matches!(signature, NOISE_TABLE_INLINE_NAME | NOISE_TABLE_FILE_NAME) {
                    let name = self.body.as_literal(args[1]).unwrap().unwrap_str();
                    self.ctx.func.interner.get_or_intern(name)
                } else {
                    let name = format!("unnamed{idx}");
                    self.ctx.func.interner.get_or_intern(name)
                };
                let log = builtin == BuiltIn::noise_table_log;
                let noise_table = NoiseTable::new([(0.0, 0.0)], log, name, idx);
                self.ctx.call1(CallBackKind::NoiseTable(Box::new(noise_table)), &[])
            }

            BuiltIn::abstime => self.ctx.use_param(ParamKind::Abstime),

            BuiltIn::ddt => {
                if self.ctx.no_equations {
                    return F_ZERO;
                }
                let arg = self.lower_expr(args[0]);
                self.ctx.call1(CallBackKind::TimeDerivative, &[arg])
            }

            BuiltIn::idt | BuiltIn::idtmod if self.ctx.no_equations => {
                match signature {
                    IDT_NO_IC => F_ZERO, // fair enough approximation
                    _ => self.lower_expr(args[1]),
                }
            }

            BuiltIn::idt => {
                let kind = match_signature! {
                    signature:
                        IDT_NO_IC => IdtKind::Basic,
                        IDT_IC => IdtKind::Ic,
                        // we currently do not support tolerance
                        IDT_IC_ASSERT | IDT_IC_ASSERT_TOL | IDT_IC_ASSERT_NATURE => IdtKind::Assert
                };

                self.lower_integral(kind, args)
            }

            BuiltIn::idtmod => {
                let kind = match_signature! {
                    signature:
                        IDTMOD_NO_IC => IdtKind::Basic,
                        IDTMOD_IC => IdtKind::Ic,
                        IDTMOD_IC_MODULUS => IdtKind::Modulus,
                        // we currently do not support tolerance
                        IDTMOD_IC_MODULUS_OFFSET
                        | IDTMOD_IC_MODULUS_OFFSET_TOL
                        | IDTMOD_IC_MODULUS_OFFSET_NATURE => IdtKind::ModulusOffset
                };

                self.lower_integral(kind, args)
            }

            BuiltIn::flow => {
                let res = match_signature! {
                    signature:
                        NATURE_ACCESS_NODES|NATURE_ACCESS_NODE_GND => self.nodes_from_args(
                            args,
                            |hi, lo| ParamKind::Current(CurrentKind::Unnamed{hi,lo})
                        ),
                        NATURE_ACCESS_BRANCH => self.ctx.use_param(ParamKind::Current(
                            CurrentKind::Branch(self.body.into_branch(args[0]))
                        )),
                        NATURE_ACCESS_PORT_FLOW => self.ctx.use_param(ParamKind::Current(
                            CurrentKind::Port(self.body.into_port_flow(args[0]))
                        ))
                };
                // AB: Do not divide flow probe.
                //     Flow unknowns correspond to the flow of a single parallel instance.
                //     HIR equation describes a single parallel instance.
                //     Handle $mfactor at a lower level.
                // let mfactor = self.ctx.use_param(ParamKind::ParamSysFun(ParamSysFun::mfactor));
                // return self.ctx.ins().fdiv(res, mfactor);
                return res;
            }
            BuiltIn::potential => {
                match_signature! {
                    signature:
                        NATURE_ACCESS_NODES|NATURE_ACCESS_NODE_GND => self.nodes_from_args( args, |hi,lo|ParamKind::Voltage{hi,lo}),
                        NATURE_ACCESS_BRANCH => {
                            let branch = self.body.into_branch(args[0]).kind(self.ctx.db);
                            self.ctx.nodes(branch.unwrap_hi_node(), branch.lo_node(), |hi, lo| ParamKind::Voltage{ hi, lo })
                        }
                }
            }
            BuiltIn::vt => {
                // TODO make this a database input
                const KB: f64 = 1.3806488e-23;
                const Q: f64 = 1.602176565e-19;

                let fac = self.ctx.fconst(KB / Q);
                let temp = match args.get(0) {
                    Some(temp) => self.lower_expr(*temp),
                    None => self.ctx.use_param(ParamKind::Temperature),
                };

                self.ctx.ins().fmul(fac, temp)
            }

            BuiltIn::ddx => {
                let val = self.lower_expr(args[0]);
                let unknown = self.lower_expr(args[1]);
                let call = if signature == DDX_POT {
                    // TODO how to handle gnd nodes?
                    let node = self.ctx.unwrap_node(unknown);
                    CallBackKind::NodeDerivative(node)
                } else {
                    CallBackKind::Derivative(self.ctx.dfg().value_def(unknown).unwrap_param())
                };
                self.ctx.call1(call, &[val])
            }
            BuiltIn::temperature => self.ctx.use_param(ParamKind::Temperature),
            BuiltIn::simparam => {
                let arg0 = self.lower_expr(args[0]);
                match_signature! {signature:
                    SIMPARAM_NO_DEFAULT => self.ctx.call1(CallBackKind::SimParam, &[arg0]),
                    SIMPARAM_DEFAULT => {
                        let arg1 = self.lower_expr(args[1]);
                        self.ctx.call1(CallBackKind::SimParamOpt, &[arg0, arg1])
                    }
                }
            }
            BuiltIn::simparam_str => {
                let arg0 = self.lower_expr(args[0]);
                self.ctx.call1(CallBackKind::SimParamStr, &[arg0])
            }
            BuiltIn::param_given => self
                .ctx
                .use_param(ParamKind::ParamGiven { param: self.body.into_parameter(args[0]) }),
            BuiltIn::port_connected => {
                self.ctx.use_param(ParamKind::PortConnected { port: self.body.into_node(args[0]) })
            }
            BuiltIn::bound_step => {
                let step_size = self.lower_expr(args[0]);
                self.ctx.def_place(PlaceKind::BoundStep, step_size);
                GRAVESTONE
            }

            BuiltIn::limit if signature == LIMIT_BUILTIN_FUNCTION && !self.ctx.no_equations => {
                let new_val = self.lower_expr(args[0]);
                let state = self.ctx.start_limit(new_val);
                let prev_val = self.ctx.use_param(ParamKind::PrevState(state));
                let name = self.body.as_literal(args[1]).unwrap().unwrap_str();
                let name = self.ctx.func.interner.get_or_intern(name);
                let mut call_args = vec![new_val, prev_val];
                call_args.extend(args[2..].iter().map(|arg| self.lower_expr(*arg)));

                let enable_lim = self.ctx.use_param(ParamKind::EnableLim);
                let res = self.ctx.make_select(enable_lim, |func, lim| {
                    if lim {
                        func.call1(
                            CallBackKind::BuiltinLimit { name, num_args: args.len() as u32 },
                            &call_args,
                        )
                    } else {
                        new_val
                    }
                });

                self.ctx.finish_limit(state, res)
            }
            BuiltIn::discontinuity => {
                // without an argument it behaves as $discontinuity(0)
                let degree = args.first().map_or(ZERO, |&arg| self.lower_expr(arg));
                let in_limit = self.ctx.inside_lim;
                self.ctx.call(CallBackKind::Discontinuity { in_limit }, &[degree]);
                GRAVESTONE
            }
            BuiltIn::finish => {
                // Finish code is 1 (used for translation MIR->IR)
                let call_args = vec![];
                self.ctx.call(CallBackKind::SetRetFlag(RetFlag::Finish), &call_args);
                GRAVESTONE
            }

            BuiltIn::stop => {
                // Stop code is 2 (used for translation MIR->IR)
                let call_args = vec![];
                self.ctx.call(CallBackKind::SetRetFlag(RetFlag::Stop), &call_args);
                GRAVESTONE
            }

            BuiltIn::absdelay => {
                let delay_idx = self.ctx.intern.absdelay_equations.len() as u32;
                let y_expr = self.lower_expr(args[0]);
                let mut td = self.lower_expr(args[1]);
                let has_maxdelay = signature == ABSDELAY_MAX;
                if has_maxdelay {
                    let tdmax = self.lower_expr(args[2]);
                    // Store the raw (unclamped) upper bound for OSDI exposure.
                    self.ctx.def_place(PlaceKind::AbsDelayMax(delay_idx), tdmax);
                    let use_td = self.ctx.ins().fle(td, tdmax);
                    td = self.lower_select_with(use_td, |_| td, |_| tdmax);
                }

                // Synthetic input node: equation V(y_synth) = y_expr
                let (eq_y, y_val) =
                    self.ctx.implicit_equation(ImplicitEquationKind::AbsDelayInput(delay_idx));
                // Output node: equation stamped entirely by the simulator (history lookup)
                let (eq_z, z_val) =
                    self.ctx.implicit_equation(ImplicitEquationKind::AbsDelayOutput(delay_idx));

                self.ctx.intern.absdelay_equations.push((eq_y, eq_z, has_maxdelay));

                // Resistive residual for eq_y: y_expr - V(y_synth) = 0
                let resist_y = self.ctx.ins().fsub(y_expr, y_val);
                self.ctx.def_resist_residual(resist_y, eq_y);

                // Store td so the simulator can read it during matrix stamping
                self.ctx.def_place(PlaceKind::AbsDelayTime(delay_idx), td);

                // The absdelay result is V(z); eq_z's equation is handled by the simulator
                z_val
            }
            BuiltIn::slew if !self.ctx.compact && args.len() > 1 => self.lower_slew(args),
            BuiltIn::transition if !self.ctx.compact => self.lower_transition(args),
            BuiltIn::slew | BuiltIn::transition | BuiltIn::limit => self.lower_expr(args[0]),
            BuiltIn::last_crossing if !self.ctx.compact => self.lower_last_crossing(args),
            // compact models have no crossings
            BuiltIn::last_crossing => self.ctx.fconst(-1.0),

            BuiltIn::laplace_nd
            | BuiltIn::laplace_np
            | BuiltIn::laplace_zd
            | BuiltIn::laplace_zp => self.lower_laplace(builtin, args),

            BuiltIn::random
            | BuiltIn::arandom
            | BuiltIn::dist_uniform
            | BuiltIn::dist_normal
            | BuiltIn::dist_exponential
            | BuiltIn::dist_poisson
            | BuiltIn::dist_chi_square
            | BuiltIn::dist_t
            | BuiltIn::dist_erlang
            | BuiltIn::rdist_uniform
            | BuiltIn::rdist_normal
            | BuiltIn::rdist_exponential
            | BuiltIn::rdist_poisson
            | BuiltIn::rdist_chi_square
            | BuiltIn::rdist_t
            | BuiltIn::rdist_erlang => self.lower_random(builtin, signature, args),

            _ => unreachable!(),
        }
    }

    /// Lowers `$random`/`$arandom`/`$dist_*`/`$rdist_*`.
    ///
    /// - `$arandom(seed, type)`, `$rdist_*(seed, ..., type)` return the mean of the
    ///   distribution (0, (start + end) / 2, mean, df; 0 for `$rdist_t`), the seed
    ///   is ignored.
    /// - `$random(var)`, `$arandom(var)`, `$dist_*(var, ...)`,
    ///   `$rdist_*(var, ...)`: the generator state is the variable.
    /// - In initializers `$arandom(constant)` and `$rdist_*(constant, ...)` are
    ///   pure: they return the first value of the sequence of the seed.
    /// - `$random()`, `$arandom()`, `$arandom(constant)`,
    ///   `$rdist_*(constant, ...)`: the generator state is hidden state. Each
    ///   call site gets a site id. Init seeds the state with the constant or
    ///   (without one) with the entity seed mixed with the site id.
    ///
    /// A generator call computes the next state and returns its random value.
    fn lower_random(
        &mut self,
        builtin: BuiltIn,
        signature: hir::signatures::Signature,
        args: &[ExprId],
    ) -> Value {
        // IEEE 1364-2005 generator (--ieee1364)
        let ieee1364 = self.ctx.db.ieee1364_flag();
        let gen = match builtin {
            BuiltIn::dist_uniform => RandomGen::UniformInt,
            BuiltIn::dist_normal => RandomGen::NormalInt,
            BuiltIn::dist_exponential => RandomGen::ExponentialInt,
            BuiltIn::dist_poisson => RandomGen::PoissonInt,
            BuiltIn::dist_chi_square => RandomGen::ChiSquareInt,
            BuiltIn::dist_t => RandomGen::TInt,
            BuiltIn::dist_erlang => RandomGen::ErlangInt,
            BuiltIn::rdist_uniform => RandomGen::UniformReal,
            BuiltIn::rdist_normal => RandomGen::NormalReal,
            BuiltIn::rdist_exponential => RandomGen::ExponentialReal,
            BuiltIn::rdist_poisson => RandomGen::PoissonReal,
            BuiltIn::rdist_chi_square => RandomGen::ChiSquareReal,
            BuiltIn::rdist_t => RandomGen::TReal,
            BuiltIn::rdist_erlang => RandomGen::ErlangReal,
            _ => RandomGen::Random,
        };
        let next_cb = CallBackKind::RandomNext { gen, ieee1364 };
        let value_cb = CallBackKind::RandomValue { gen, ieee1364 };
        let zero = if gen.is_real() { F_ZERO } else { ZERO };
        // RandomNext and RandomValue both take the old state (followed by the
        // generator arguments)
        match RandomForm::new(builtin, signature).unwrap() {
            RandomForm::Typed if builtin == BuiltIn::rdist_uniform => {
                let start = self.lower_expr(args[1]);
                let end = self.lower_expr(args[2]);
                let sum = self.ctx.ins().fadd(start, end);
                let half = self.ctx.fconst(0.5);
                self.ctx.ins().fmul(sum, half)
            }
            // mean, mean, df
            RandomForm::Typed
                if matches!(
                    builtin,
                    BuiltIn::rdist_normal
                        | BuiltIn::rdist_exponential
                        | BuiltIn::rdist_poisson
                        | BuiltIn::rdist_chi_square
                ) =>
            {
                self.lower_expr(args[1])
            }
            // mean
            RandomForm::Typed if builtin == BuiltIn::rdist_erlang => self.lower_expr(args[2]),
            // $arandom, $rdist_t (0 also for df <= 1, where the mean is undefined)
            RandomForm::Typed => zero,
            RandomForm::VarSeed => {
                let state = self.lower_expr(args[0]);
                let mut operands = vec![state];
                operands.extend(args[1..].iter().map(|&arg| self.lower_expr(arg)));
                let next = self.ctx.call1(next_cb, &operands);
                let dst = self.body.get_expr(args[0]).as_assignment_lhs();
                self.ctx.def_place(dst.into(), next);
                self.ctx.call1(value_cb, &operands)
            }
            RandomForm::ConstSeed if self.ctx.pure_random => {
                let operands: Vec<_> = args.iter().map(|&arg| self.lower_expr(arg)).collect();
                self.ctx.call1(value_cb, &operands)
            }
            // rejected by validation (requires full Verilog-A semantics)
            _ if self.ctx.compact || self.ctx.pure_random => zero,
            _ => {
                let idx = self.ctx.num_randoms;
                self.ctx.num_randoms += 1;
                if let Some(&seed) = args.first() {
                    self.ctx.random_seeds.push((idx, self.body.to_body(), seed));
                }
                // the current state (initialized with the accepted state at entry) so that
                // each execution of the call (e.g. in a loop) advances the generator
                let state = self.ctx.use_place(PlaceKind::RandomOutput(idx));
                // the arguments after the (constant) seed
                let mut operands = vec![state];
                operands.extend(args.iter().skip(1).map(|&arg| self.lower_expr(arg)));
                let next = self.ctx.call1(next_cb, &operands);
                self.ctx.def_place(PlaceKind::RandomOutput(idx), next);
                self.ctx.call1(value_cb, &operands)
            }
        }
    }

    /// Lowers `slew(x, max_pos_slew_rate [, max_neg_slew_rate])`.
    ///
    /// The output of each call site is hidden state (`last_x`). If `dt != 0` and
    /// `$abstime != 0` the change `x - last_x` is limited to
    /// `[max_neg_slew_rate * dt, max_pos_slew_rate * dt]`. Otherwise the output is
    /// `x`. The negative rate defaults to `-max_pos_slew_rate`. While slewing the
    /// derivative of the output with respect to `x` is zero.
    fn lower_slew(&mut self, args: &[ExprId]) -> Value {
        let x = self.lower_expr(args[0]);
        let max_slew = self.lower_expr(args[1]);
        let min_slew = if let Some(&arg) = args.get(2) {
            self.lower_expr(arg)
        } else {
            self.ctx.ins().fneg(max_slew)
        };

        let idx = self.ctx.num_slews;
        self.ctx.num_slews += 1;
        let last_x = self.ctx.use_param(ParamKind::HiddenState(HiddenStateKey::Slew(idx)));
        let dt = self.ctx.use_param(ParamKind::TimeStep);
        let t = self.ctx.use_param(ParamKind::Abstime);

        let dt_nonzero = self.ctx.ins().fne(dt, F_ZERO);
        let t_nonzero = self.ctx.ins().fne(t, F_ZERO);
        let limit = self.lower_select_with(dt_nonzero, |_| t_nonzero, |_| FALSE);
        let x = self.lower_select_with(
            limit,
            |mut ctx| {
                let delta = ctx.ctx.ins().fsub(x, last_x);
                let max_delta = ctx.ctx.ins().fmul(max_slew, dt);
                let rising = ctx.ctx.ins().fgt(delta, max_delta);
                ctx.lower_select_with(
                    rising,
                    |ctx| ctx.ctx.ins().fadd(last_x, max_delta),
                    |mut ctx| {
                        let min_delta = ctx.ctx.ins().fmul(min_slew, dt);
                        let falling = ctx.ctx.ins().flt(delta, min_delta);
                        ctx.lower_select_with(
                            falling,
                            |ctx| ctx.ctx.ins().fadd(last_x, min_delta),
                            |_| x,
                        )
                    },
                )
            },
            |_| x,
        );
        self.ctx.def_place(PlaceKind::SlewOutput(idx), x);
        x
    }

    /// Lowers `transition(x [, td [, tr [, tf [, time_tol]]]])`.
    ///
    /// The input of each call site is hidden state. Eval stores `$abstime + td`,
    /// `tr`, `tf`, and `time_tol` for the simulator, which computes the output
    /// waveform. If `dt > 0` the output is read from the slot written by the
    /// simulator (its derivative with respect to `x` is zero). Otherwise the output
    /// is `x`. `td`, `tr`, and `time_tol` default to 0, `tf` defaults to `tr`.
    /// Negative values are clamped to 0.
    fn lower_transition(&mut self, args: &[ExprId]) -> Value {
        let x = self.lower_expr(args[0]);
        let mut arg = |i: usize| args.get(i).map(|&arg| self.lower_expr(arg));
        let td = arg(1).unwrap_or(F_ZERO);
        let tr = arg(2).unwrap_or(F_ZERO);
        let tf = arg(3).unwrap_or(tr);
        let time_tol = arg(4).unwrap_or(F_ZERO);
        // negative delays, transition times and tolerances are treated as 0
        let [td, tr, tf, time_tol] = [td, tr, tf, time_tol].map(|val| {
            let positive = self.ctx.ins().fgt(val, F_ZERO);
            self.lower_select_with(positive, |_| val, |_| F_ZERO)
        });

        let idx = self.ctx.num_transitions;
        self.ctx.num_transitions += 1;
        let t = self.ctx.use_param(ParamKind::Abstime);
        let begin = self.ctx.ins().fadd(t, td);
        for (slot, val) in [
            (TransitionSlot::Input, x),
            (TransitionSlot::Begin, begin),
            (TransitionSlot::Rise, tr),
            (TransitionSlot::Fall, tf),
            (TransitionSlot::TimeTol, time_tol),
        ] {
            self.ctx.def_place(PlaceKind::Transition(idx, slot), val);
        }

        let dt = self.ctx.use_param(ParamKind::TimeStep);
        let advanced = self.ctx.ins().fgt(dt, F_ZERO);
        self.lower_select_with(
            advanced,
            |ctx| ctx.ctx.use_param(ParamKind::TransitionOutput(idx)),
            |_| x,
        )
    }

    /// Lowers `last_crossing(x [, direction])`.
    ///
    /// Each call site keeps the times of the last rising and falling zero crossings
    /// (-1 if none), the last nonzero value of `x`, and `x` as hidden state. If
    /// `dt > 0` and `x` changed its sign since the last accepted point (a zero
    /// counts as the sign of the last nonzero value) the crossing time is
    /// interpolated linearly. Returns the time of the last falling (`direction < 0`),
    /// rising (`direction > 0`), or any (`direction == 0`, default) crossing.
    fn lower_last_crossing(&mut self, args: &[ExprId]) -> Value {
        let x = self.lower_expr(args[0]);
        let dir = args.get(1).map(|&arg| self.lower_expr(arg));

        let idx = self.ctx.num_last_crossings;
        self.ctx.num_last_crossings += 1;
        let state = |ctx: &mut LoweringCtx, slot| {
            ctx.use_param(ParamKind::HiddenState(HiddenStateKey::LastCrossing(idx, slot)))
        };
        let rising_t = state(self.ctx, CrossingSlot::Rising);
        let falling_t = state(self.ctx, CrossingSlot::Falling);
        let last_nz = state(self.ctx, CrossingSlot::LastNonZero);
        let last_x = state(self.ctx, CrossingSlot::Input);
        let dt = self.ctx.use_param(ParamKind::TimeStep);
        let t = self.ctx.use_param(ParamKind::Abstime);

        let x_zero = self.ctx.ins().feq(x, F_ZERO);
        let new_nz = self.lower_select_with(x_zero, |_| last_nz, |_| x);
        self.ctx.def_place(PlaceKind::LastCrossingOutput(idx, CrossingSlot::LastNonZero), new_nz);
        self.ctx.def_place(PlaceKind::LastCrossingOutput(idx, CrossingSlot::Input), x);

        // sign of the last point, a zero has the sign of the last nonzero value
        let last_zero = self.ctx.ins().feq(last_x, F_ZERO);
        let last_sign = self.lower_select_with(last_zero, |_| last_nz, |_| last_x);

        let crossing_time = |ctx: &mut LoweringCtx| {
            // t - x / (x - last_x) * dt
            let dx = ctx.ins().fsub(x, last_x);
            let frac = ctx.ins().fdiv(x, dx);
            let back = ctx.ins().fmul(frac, dt);
            ctx.ins().fsub(t, back)
        };
        let advanced = self.ctx.ins().fgt(dt, F_ZERO);
        let x_pos = self.ctx.ins().fgt(x, F_ZERO);
        let x_neg = self.ctx.ins().flt(x, F_ZERO);
        let last_pos = self.ctx.ins().fgt(last_sign, F_ZERO);
        let last_neg = self.ctx.ins().flt(last_sign, F_ZERO);
        let rises = self.lower_select_with(
            advanced,
            |mut ctx| ctx.lower_select_with(x_pos, |_| last_neg, |_| FALSE),
            |_| FALSE,
        );
        let falls = self.lower_select_with(
            advanced,
            |mut ctx| ctx.lower_select_with(x_neg, |_| last_pos, |_| FALSE),
            |_| FALSE,
        );
        let rising_t = self.lower_select_with(rises, |ctx| crossing_time(ctx.ctx), |_| rising_t);
        let falling_t = self.lower_select_with(falls, |ctx| crossing_time(ctx.ctx), |_| falling_t);
        self.ctx.def_place(PlaceKind::LastCrossingOutput(idx, CrossingSlot::Rising), rising_t);
        self.ctx.def_place(PlaceKind::LastCrossingOutput(idx, CrossingSlot::Falling), falling_t);

        let falling_later = self.ctx.ins().fgt(falling_t, rising_t);
        let any_t = self.lower_select_with(falling_later, |_| falling_t, |_| rising_t);
        let Some(dir) = dir else { return any_t };
        let falling = self.ctx.ins().ilt(dir, ZERO);
        self.lower_select_with(
            falling,
            |_| falling_t,
            |mut ctx| {
                let rising = ctx.ctx.ins().igt(dir, ZERO);
                ctx.lower_select_with(rising, |_| rising_t, |_| any_t)
            },
        )
    }

    /// Lowers `laplace_nd`/`laplace_np`/`laplace_zd`/`laplace_zp(in, num_or_zero, den_or_pole
    /// [, tol|nature])`.
    ///
    /// The transfer function `H(s) = num(s)/den(s)` is converted at compile time into an
    /// equivalent controllable-canonical-form state-space realization (a small system of
    /// first-order ODEs), reusing the same `idt`-style implicit-equation + resistive/reactive
    /// residual machinery as the `idt()` builtin. The output is then a purely algebraic
    /// combination of the resulting state values, so this needs no special-casing anywhere
    /// downstream (`sim_back`/`osdi` treat the states as ordinary implicit unknowns).
    /// The optional trailing tolerance/nature argument is accepted for signature compatibility
    /// but has no effect: the realization is an exact algebraic transformation, not an
    /// approximation that could benefit from an error tolerance.
    fn lower_laplace(&mut self, kind: BuiltIn, args: &[ExprId]) -> Value {
        let input = self.lower_expr(args[0]);

        let num_is_roots = matches!(kind, BuiltIn::laplace_zd | BuiltIn::laplace_zp);
        let den_is_roots = matches!(kind, BuiltIn::laplace_np | BuiltIn::laplace_zp);

        let num = self.lower_laplace_array_arg(args[1]);
        let den = self.lower_laplace_array_arg(args[2]);

        let num = if num_is_roots { self.laplace_roots_to_poly(&num) } else { num };
        let den = if den_is_roots { self.laplace_roots_to_poly(&den) } else { den };

        self.laplace_state_space(input, &num, &den)
    }

    /// Lowers a `num`/`den` (or `zero`/`pole`) argument of a `laplace_*` call to its element
    /// `Value`s, in ascending order. Two shapes are accepted (see `hir_ty::inference::
    /// infere_laplace_array_arg`): a bare reference to a module-body array variable, read
    /// directly via `ctx.read_variable` per element (no array-literal `ExprId`s exist for this
    /// case at all); or an ordinary array-literal expression (`'{a, b, c}'`/`{a, b, c}`), whose
    /// elements are lowered individually via `lower_expr` (falling back to treating the whole
    /// expression as a single-element array if it's neither — defensive, not expected to
    /// trigger given the type-level `ArrayAnyLength` requirement).
    fn lower_laplace_array_arg(&mut self, expr: ExprId) -> Vec<Value> {
        // The coefficients are real numbers. An element is cast here if it is an integer:
        // a vector of integers only (`{0, 1}`) is of an integer type as a whole, and the
        // cast of the whole vector is not part of its elements.
        if let Some(vars) = self.body.array_var_ref(expr) {
            return vars
                .iter()
                .map(|&var| {
                    let val = self.ctx.read_variable(var);
                    match var.ty(self.ctx.db) {
                        Type::Integer => self.ctx.insert_cast(val, &Type::Integer, &Type::Real),
                        _ => val,
                    }
                })
                .collect();
        }

        let elem_ids: Vec<ExprId> = match self.body.get_expr(expr) {
            Expr::Array(elems) => elems.to_vec(),
            _ => vec![expr],
        };
        elem_ids
            .iter()
            .map(|&e| {
                // A literal 0 is F_ZERO, also in a vector that casts its integers: zero
                // stays recognizable as zero (see laplace_state_space)
                if matches!(self.body.get_expr(e), Expr::Literal(Literal::Int(0))) {
                    return F_ZERO;
                }
                let val = self.lower_expr(e);
                match self.resolved_ty(e) {
                    Type::Integer => self.ctx.insert_cast(val, &Type::Integer, &Type::Real),
                    _ => val,
                }
            })
            .collect()
    }

    /// Expands roots into the coefficients of their polynomial, `poly[i]` being the
    /// coefficient of `s^i`.
    ///
    /// The roots are pairs of numbers, the real and the imaginary part of each root, and
    /// the polynomial is the product of `1 - s/root`, with the factor `s` for a root at
    /// the origin (Verilog-AMS 2023, 4.5.11.1). A complex root comes with its conjugate
    /// and the coefficients of the product are real; they are complex on the way, since
    /// the factors are multiplied one at a time.
    fn laplace_roots_to_poly(&mut self, roots: &[Value]) -> Vec<Value> {
        let mut poly = vec![(F_ONE, F_ZERO)];
        for root in roots.chunks(2) {
            let re = root[0];
            let im = root.get(1).copied().unwrap_or(F_ZERO);
            let re2 = self.ctx.ins().fmul(re, re);
            let im2 = self.ctx.ins().fmul(im, im);
            let norm = self.ctx.ins().fadd(re2, im2);
            let at_origin = self.ctx.ins().feq(norm, F_ZERO);
            // the factor c0 + c1 s: s at the origin, 1 - s conj(root) / |root|^2 elsewhere
            let [c0, c1_re, c1_im] = self.lower_multi_select(at_origin, |ctx, at_origin| {
                if at_origin {
                    [F_ZERO, F_ONE, F_ZERO]
                } else {
                    let neg_re = ctx.ctx.ins().fneg(re);
                    [F_ONE, ctx.ctx.ins().fdiv(neg_re, norm), ctx.ctx.ins().fdiv(im, norm)]
                }
            });

            let n = poly.len();
            let mut next = Vec::with_capacity(n + 1);
            for i in 0..=n {
                // c0 * poly[i] + c1 * poly[i - 1]
                let (mut sum_re, mut sum_im) = (F_ZERO, F_ZERO);
                if i < n {
                    let (p_re, p_im) = poly[i];
                    sum_re = self.ctx.ins().fmul(c0, p_re);
                    sum_im = self.ctx.ins().fmul(c0, p_im);
                }
                if i >= 1 {
                    let (p_re, p_im) = poly[i - 1];
                    let re_re = self.ctx.ins().fmul(c1_re, p_re);
                    let im_im = self.ctx.ins().fmul(c1_im, p_im);
                    let term_re = self.ctx.ins().fsub(re_re, im_im);
                    let re_im = self.ctx.ins().fmul(c1_re, p_im);
                    let im_re = self.ctx.ins().fmul(c1_im, p_re);
                    let term_im = self.ctx.ins().fadd(re_im, im_re);
                    sum_re = self.ctx.ins().fadd(sum_re, term_re);
                    sum_im = self.ctx.ins().fadd(sum_im, term_im);
                }
                next.push((sum_re, sum_im));
            }
            poly = next;
        }
        poly.into_iter().map(|(re, _)| re).collect()
    }

    /// Builds a realization of `H(s) = num(s)/den(s)` (both ascending-power coefficient lists,
    /// `den` non-empty) driven by `input`, and returns the algebraic output value `y`.
    ///
    /// `num = quot * den + rem` with a remainder of a lower degree than `den`. The remainder
    /// over `den` is realized in controllable canonical form. The quotient is a polynomial in
    /// `s`, empty if `num` is of a lower degree than `den`: its constant is a direct
    /// feedthrough, and every further power of `s` is one more unknown, the time derivative of
    /// the one before it.
    fn laplace_state_space(&mut self, input: Value, num: &[Value], den: &[Value]) -> Value {
        // Coefficients that are zero at compile time at the top of the denominator do not
        // count for its degree: the highest coefficient is divided by. A denominator of
        // literal zeros only is rejected by the validation; should one get here, its
        // lowest coefficient is kept.
        let den_len = den.iter().rposition(|&a| a != F_ZERO).map_or(1, |i| i + 1);
        let den = &den[..den_len.min(den.len())];
        assert!(!den.is_empty(), "laplace filter without denominator coefficients");

        let n = den.len() - 1;
        let a_n = den[n];

        // Coefficients that are zero at compile time at the top of the numerator do not
        // count for its degree: each of them would add a quotient term of zero, with an
        // equation of its own for one more time derivative.
        let num_len = num.iter().rposition(|&b| b != F_ZERO).map_or(0, |i| i + 1);
        let num = &num[..num_len];

        let mut rem = num.to_vec();
        let mut quot = vec![F_ZERO; num.len().saturating_sub(n)];
        for k in (0..quot.len()).rev() {
            let q = self.ctx.ins().fdiv(rem[n + k], a_n);
            quot[k] = q;
            for i in 0..n {
                let term = self.ctx.ins().fmul(q, den[i]);
                rem[i + k] = self.ctx.ins().fsub(rem[i + k], term);
            }
        }
        rem.truncate(n);

        // y = quot(s) u + ...
        let mut y = F_ZERO;
        let mut derivative = input;
        for (k, &q) in quot.iter().enumerate() {
            if k > 0 {
                // unknown - ddt(derivative) = 0
                let idx = self.ctx.intern.implicit_equations.len() as u32;
                let (eq, unknown) =
                    self.ctx.implicit_equation(ImplicitEquationKind::LaplaceState(idx));
                let react = self.ctx.ins().fneg(derivative);
                self.ctx.def_resist_residual(unknown, eq);
                self.ctx.def_react_residual(react, eq);
                derivative = unknown;
            }
            let term = self.ctx.ins().fmul(q, derivative);
            y = self.ctx.ins().fadd(y, term);
        }
        if n == 0 {
            return y;
        }

        // Normalized (monic) denominator coefficients a_bar_i = den[i] / a_n, i in 0..n.
        let a_bar: Vec<Value> = (0..n).map(|i| self.ctx.ins().fdiv(den[i], a_n)).collect();

        // c_i = rem[i] / a_n, i in 0..n (0 if out of range).
        let c: Vec<Value> = (0..n)
            .map(|i| {
                let r_i = rem.get(i).copied().unwrap_or(F_ZERO);
                self.ctx.ins().fdiv(r_i, a_n)
            })
            .collect();

        // n state implicit equations, each an idt-style reactive/resistive residual pair.
        let mut states = Vec::with_capacity(n);
        for _ in 0..n {
            let idx = self.ctx.intern.implicit_equations.len() as u32;
            let state = self.ctx.implicit_equation(ImplicitEquationKind::LaplaceState(idx));
            states.push(state);
        }

        for i in 0..n {
            let (eq, _) = states[i];
            let resist = if i + 1 < n {
                // dx_i/dt = x_{i+1}  =>  resistive residual = -x_{i+1}
                self.ctx.ins().fneg(states[i + 1].1)
            } else {
                // dx_{n-1}/dt = u - sum_j a_bar_j * x_j  =>  resistive residual = (sum) - u
                let mut acc = F_ZERO;
                for j in 0..n {
                    let term = self.ctx.ins().fmul(a_bar[j], states[j].1);
                    acc = self.ctx.ins().fadd(acc, term);
                }
                self.ctx.ins().fsub(acc, input)
            };
            self.ctx.def_resist_residual(resist, eq);
            self.ctx.def_react_residual(states[i].1, eq);
        }

        // y += sum_i c_i * x_i
        for i in 0..n {
            let term = self.ctx.ins().fmul(c[i], states[i].1);
            y = self.ctx.ins().fadd(y, term);
        }
        y
    }

    fn lower_integral(&mut self, kind: IdtKind, args: &[ExprId]) -> Value {
        let (equation, val) = self.ctx.implicit_equation(ImplicitEquationKind::Idt(kind));

        let integrating = self.ctx.use_param(ParamKind::EnableIntegration);
        let mut enable_integral = integrating;
        if kind.has_assert() {
            enable_integral = self.lower_select_with(
                enable_integral,
                |mut s| {
                    let assert = s.lower_expr(args[2]);
                    s.ctx.ins().feq(assert, F_ZERO)
                },
                |_| FALSE,
            )
        }

        let residual = self.lower_multi_select(enable_integral, |mut ctx, branch| {
            if branch {
                if kind.has_modulus() {
                    let modulus = ctx.lower_expr(args[2]);
                    let (min, max) = if kind.has_offset() {
                        let offset = ctx.lower_expr(args[3]);
                        (offset, ctx.ctx.ins().fadd(offset, modulus))
                    } else {
                        (F_ZERO, modulus)
                    };
                    let too_large = ctx.ctx.ins().fgt(val, max);
                    ctx.lower_multi_select(too_large, |mut ctx, too_large| {
                        if too_large {
                            [ctx.ctx.ins().fsub(val, min), F_ZERO]
                        } else {
                            let too_small = ctx.ctx.ins().flt(val, min);
                            ctx.lower_multi_select(too_small, |mut ctx, too_small| {
                                if too_small {
                                    [ctx.ctx.ins().fsub(val, min), F_ZERO]
                                } else {
                                    let arg = ctx.lower_expr(args[0]);
                                    [ctx.ctx.ins().fneg(arg), val]
                                }
                            })
                        }
                    })
                } else {
                    let arg = ctx.lower_expr(args[0]);
                    [ctx.ctx.ins().fneg(arg), val]
                }
            } else {
                let ic = if kind.has_ic() { ctx.lower_expr(args[1]) } else { F_ZERO };
                // While the analysis does not integrate, the unknown is the initial
                // condition, and it is what the module stores as the integral: a simulator
                // that takes the integral at the start of a transient from this evaluation
                // then starts from the initial condition. A reset during the integration
                // and the circular integrator store what they stored before.
                let stored = if kind.has_modulus() {
                    F_ZERO
                } else if kind.has_assert() {
                    let [stored] = ctx.lower_multi_select(integrating, |_, integrating| {
                        [if integrating { F_ZERO } else { val }]
                    });
                    stored
                } else {
                    val
                };
                [ctx.ctx.ins().fsub(val, ic), stored]
            }
        });

        self.ctx.def_resist_residual(residual[0], equation);
        self.ctx.def_react_residual(residual[1], equation);

        val
    }

    pub fn resolved_ty(&self, expr: ExprId) -> Type {
        self.body
            .needs_cast(expr)
            .map(|(_, dst)| dst.to_owned())
            .unwrap_or_else(|| self.body.expr_type(expr))
    }

    pub fn lower_body(&mut self, body: Body, i: usize) -> Value {
        let expr = body.borrow().get_entry_expr(i);
        BodyLoweringCtx { ctx: self.ctx, body: body.borrow(), path: self.path }.lower_expr(expr)
    }
}

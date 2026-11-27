use std::collections::HashMap;

use thin_vec::ThinVec;
use typed_index_collections::TiVec as IndexVec;

use crate::Symbol;
use crate::frontend::ast::{self, *};
use crate::ir::BasicBlocks;
use crate::ir::kirie::{self, *};
use crate::structs::Stack;
use crate::types::Ty;

pub struct MM {
    kirie: Kirie,
    proc_instructions: InstBlock,

    vars: Stack<HashMap<Symbol, Place>>,
    constants: HashMap<Symbol, i64>,
    scope_locals: Stack<Vec<LocalId>>,
    loop_stack: Stack<(Label, Label, usize)>,

    locals: IndexVec<LocalId, LocalDecl>,
    label_counter: u32,
}

impl MM {
    fn new(constants: HashMap<Symbol, i64>) -> Self {
        Self {
            kirie: Kirie::new(),
            proc_instructions: InstBlock::new(),
            vars: Stack::new_with(HashMap::new()),
            constants,
            scope_locals: Stack::new(),
            loop_stack: Stack::default(),
            locals: IndexVec::new(),
            label_counter: 0,
        }
    }

    pub fn munch(program: Program, constants: HashMap<Symbol, i64>) -> Kirie {
        let mm = MM::new(constants);
        mm.munch_program(program)
    }

    fn munch_program(mut self, program: Program) -> Kirie {
        use Inst::*;

        for decl in program.0 {
            match decl {
                ast::Declaration::Variable(var) => {
                    self.munch_const(*var);
                }

                ast::Declaration::Proc(proc) => {
                    let crate::frontend::ast::ProcDecl {
                        proc_name,
                        proc_args,
                        return_type,
                        block,
                        span,
                    } = *proc;
                    let ret_temp = self.fresh_local(return_type.unwrap_or(Ty::VOID), None);
                    self.vars.push(HashMap::new());

                    let arg_count = proc_args.as_ref().map_or(0, |args| args.len() as u32);
                    for (name, ty) in proc_args.into_iter().flatten() {
                        let local = self.fresh_local(ty, Some(name));
                        self.current_vars_insert(name, Place::Local(local));
                    }

                    self.munch_block(*block);
                    let mut instructions = std::mem::take(&mut self.proc_instructions);

                    let ret_label = self.fresh_label();

                    for inst in instructions.iter_mut() {
                        if matches!(inst, Return(_)) {
                            *inst = UnconditionalJump(ret_label);
                        }
                    }

                    instructions.push(LabelDecl(ret_label));
                    instructions.push(Return(return_type.map(|_| ret_temp)));
                    let instructions = BasicBlocks::from_instrs(instructions);

                    let locals = std::mem::take(&mut self.locals);
                    let fn_decl = kirie::FnDecl::new(proc_name, arg_count, locals, instructions);
                    self.kirie.push(kirie::Declaration {
                        kind: DeclKind::Fn(fn_decl),
                        span,
                    });

                    self.vars.pop();
                }
            }
        }
        self.kirie
    }

    fn munch_const(&mut self, var: Variable) {
        for name in var.names {
            let value = self.constants[&name];
            self.kirie.push(kirie::Declaration {
                kind: DeclKind::Const(ConstDecl::new(name, value)),
                span: var.span,
            });
        }
    }

    fn munch_block(&mut self, block: Block) {
        self.vars.push(HashMap::new());
        let depth = self.scope_locals.iter().len();
        self.scope_locals.push(Vec::new());
        for stmt in block.statements {
            self.munch_statement(stmt);
        }
        self.storage_dead(depth);
        self.scope_locals.pop();
        self.vars.pop();
    }

    fn munch_statement(&mut self, stmt: Statement) {
        use Inst::*;

        match stmt.kind {
            StatementKind::Variable(variable) => {
                self.munch_variable(*variable);
            }

            StatementKind::Assignment { target, value } => {
                let destination = self.munch_place(*target);
                let source = self.munch_expression(*value);
                self.emit(Store {
                    destination,
                    source,
                });
            }

            StatementKind::Block(block) => {
                self.munch_block(*block);
            }

            StatementKind::Eval(expression) => {
                self.munch_expression(*expression);
            }

            StatementKind::Return(expression) => match expression {
                Some(exp) => {
                    let temp = self.munch_expression(*exp);
                    let ret_temp = LocalId::RET;
                    self.emit(Copi {
                        destination: ret_temp,
                        source: temp,
                    });
                    self.storage_dead(0);
                    self.emit(Return(Some(ret_temp)));
                }
                None => {
                    self.storage_dead(0);
                    self.emit(Return(None));
                }
            },

            StatementKind::If {
                condition,
                then_block,
                else_branch,
            } => {
                let tlabel = self.fresh_label();
                let flabel = self.fresh_label();
                let olabel = self.fresh_label();

                self.munch_boolean_expression(*condition, tlabel, flabel);
                self.emit_label(tlabel);

                self.munch_block(*then_block);
                self.emit(UnconditionalJump(olabel));

                self.emit_label(flabel);
                if let Some(elise) = else_branch {
                    self.munch_statement(*elise);
                }
                self.emit_label(olabel);
            }

            StatementKind::While { condition, block } => {
                let clabel = self.fresh_label();
                let blabel = self.fresh_label();
                let olabel = self.fresh_label();

                self.loop_stack
                    .push((clabel, olabel, self.scope_locals.iter().len()));

                self.emit_label(clabel);
                self.munch_boolean_expression(*condition, blabel, olabel);

                self.emit_label(blabel);
                self.munch_block(*block);

                self.emit(UnconditionalJump(clabel));

                self.emit_label(olabel);

                self.loop_stack.pop();
            }

            StatementKind::Jump(state) => match state {
                JumpState::Break => {
                    if let Some((_, brk, depth)) = self.loop_stack.top().copied() {
                        self.storage_dead(depth);
                        self.emit(UnconditionalJump(brk))
                    }
                }

                JumpState::Continue => {
                    if let Some((cont, _, depth)) = self.loop_stack.top().copied() {
                        self.storage_dead(depth);
                        self.emit(UnconditionalJump(cont))
                    }
                }
            },
        }
    }

    fn munch_variable(&mut self, var: Variable) {
        use Inst::Store;

        for (name, value_expr) in var.names.into_iter().zip(var.values) {
            let local = self.fresh_local(var.ty, Some(name));
            self.storage_live(local);
            let place = Place::Local(local);
            let source = self.munch_expression(*value_expr);
            self.emit(Store {
                destination: place,
                source,
            });
            self.current_vars_insert(name, place);
        }
    }

    /// Return the storage denoted by an expression, without loading its value.
    fn munch_place(&mut self, expr: Expression) -> Place {
        let ty = expr.get_type();
        if let ExpressionKind::Variable(name) = &expr.kind
            && let Some(place) = self.current_var_get(name)
        {
            return place;
        }
        match expr.kind {
            ExpressionKind::UnaryOperation {
                operator: ast::UnOp::Deref,
                value,
            } => Place::Deref(self.munch_expression(*value)),
            kind => {
                // A borrowed rvalue needs its own addressable storage.
                let source = self.munch_expression(Expression { kind, ..expr });
                let local = self.fresh_local(ty, None);
                self.storage_live(local);
                let destination = Place::Local(local);
                self.emit(Inst::Store {
                    destination,
                    source,
                });
                destination
            }
        }
    }

    fn munch_expression(&mut self, expr: Expression) -> LocalId {
        use Inst::*;

        let ty = expr.get_type();

        if ty == Ty::BOOL {
            let temp = self.fresh_local(ty, None);
            let tlabel = self.fresh_label();
            let flabel = self.fresh_label();

            self.emit(Const {
                destination: temp,
                constant: 0,
            });

            self.munch_boolean_expression(expr, tlabel, flabel);
            self.emit_label(tlabel);

            self.emit(Const {
                destination: temp,
                constant: 1,
            });
            self.emit_label(flabel);

            temp
        } else {
            match expr.kind {
                ExpressionKind::Variable(name, ..) => self.munch_variable_value(name, ty),

                ExpressionKind::Number(num) => {
                    let temp = self.fresh_local(ty, None);
                    self.emit(Const {
                        destination: temp,
                        constant: num,
                    });
                    temp
                }

                ExpressionKind::BinaryOperation { lhs, operator, rhs } => {
                    let temp = self.fresh_local(ty, None);
                    let ltmp = self.munch_expression(*lhs);
                    let rtmp = self.munch_expression(*rhs);

                    self.emit(BinaryOperation {
                        opcode: operator.into(),
                        lhs: ltmp,
                        rhs: rtmp,
                        result: temp,
                    });

                    temp
                }

                ExpressionKind::UnaryOperation { operator, value } => {
                    let temp = self.fresh_local(ty, None);
                    match operator {
                        ast::UnOp::Ref | ast::UnOp::MutRef => {
                            let source = self.munch_place(*value);
                            self.emit(if operator == ast::UnOp::Ref {
                                Borrow {
                                    destination: temp,
                                    source,
                                }
                            } else {
                                BorrowMut {
                                    destination: temp,
                                    source,
                                }
                            });
                        }
                        ast::UnOp::Deref => {
                            let pointer = self.munch_expression(*value);
                            self.emit(Load {
                                destination: temp,
                                source: Place::Deref(pointer),
                            });
                        }
                        _ => {
                            let utmp = self.munch_expression(*value);
                            self.emit(UnaryOperation {
                                opcode: operator.into(),
                                operand: utmp,
                                result: temp,
                            });
                        }
                    }
                    temp
                }

                ExpressionKind::ProcCall {
                    proc_name,
                    proc_args,
                    ..
                } => {
                    let arg_count = proc_args.as_ref().map(|v| v.len()).unwrap_or(0);

                    let first_exp_type = proc_args
                        .as_ref()
                        .and_then(|args| args.first())
                        .map(|arg| arg.get_type())
                        .unwrap_or(Ty::ERROR);

                    // Finish nested calls before emitting this call's parameters.
                    let args: ThinVec<_> = proc_args
                        .into_iter()
                        .flatten()
                        .map(|arg| self.munch_expression(*arg))
                        .collect();
                    for (i, temp) in args.into_iter().enumerate() {
                        self.emit(Parameter {
                            nth_param: i + 1,
                            source_temp: temp,
                        });
                    }

                    let result = self.fresh_local(ty, None);
                    if proc_name.as_str() == "print" {
                        match first_exp_type {
                            Ty::INT => {
                                self.emit(ProcCall {
                                    proc_name: Symbol::intern("__print_int"),
                                    arg_count,
                                    result,
                                });
                            }
                            Ty::BOOL => {
                                self.emit(ProcCall {
                                    proc_name: Symbol::intern("__print_bool"),
                                    arg_count,
                                    result,
                                });
                            }
                            _ => {}
                        }
                    } else {
                        self.emit(ProcCall {
                            proc_name,
                            arg_count,
                            result,
                        });
                    }

                    result
                }

                _ => unreachable!(),
            }
        }
    }

    fn munch_boolean_expression(&mut self, expr: Expression, tlabel: Label, flabel: Label) {
        use Inst::*;
        use JumpOpcode::*;

        match expr.kind {
            ExpressionKind::Variable(name, ..) => {
                let temp = self.munch_variable_value(name, Ty::BOOL);

                self.emit(ConditionalJump {
                    opcode: JZ,
                    condition: temp,
                    destination: flabel,
                });

                self.emit(UnconditionalJump(tlabel));
            }

            ExpressionKind::Bool(boo) => match boo {
                true => self.emit(UnconditionalJump(tlabel)),
                false => self.emit(UnconditionalJump(flabel)),
            },

            ExpressionKind::BinaryOperation {
                lhs, operator, rhs, ..
            } => {
                use ast::BinOp::*;
                use kirie::BinOp::SUB;

                match operator {
                    Equal | NEqual | L | LTE | G | GTE => {
                        let ltmp = self.munch_expression(*lhs);
                        let rtmp = self.munch_expression(*rhs);
                        let temp = self.fresh_local(Ty::INT, None);

                        self.emit(BinaryOperation {
                            opcode: SUB,
                            lhs: ltmp,
                            rhs: rtmp,
                            result: temp,
                        });

                        self.emit(ConditionalJump {
                            opcode: operator.into(),
                            condition: temp,
                            destination: tlabel,
                        });
                        self.emit(UnconditionalJump(flabel));
                    }

                    LAnd => {
                        let olabel = self.fresh_label();

                        self.munch_boolean_expression(*lhs, olabel, flabel);
                        self.emit_label(olabel);
                        self.munch_boolean_expression(*rhs, tlabel, flabel);
                    }

                    LOr => {
                        let olabel = self.fresh_label();
                        self.munch_boolean_expression(*lhs, tlabel, olabel);
                        self.emit_label(olabel);
                        self.munch_boolean_expression(*rhs, tlabel, flabel);
                    }

                    _ => {}
                }
            }

            ExpressionKind::UnaryOperation {
                operator, value, ..
            } => {
                use ast::UnOp::*;
                if let LNot = &operator {
                    self.munch_boolean_expression(*value, flabel, tlabel);
                } else if let Deref = &operator {
                    let pointer = self.munch_expression(*value);
                    let temp = self.fresh_local(Ty::BOOL, None);
                    self.emit(Load {
                        destination: temp,
                        source: Place::Deref(pointer),
                    });
                    self.emit(ConditionalJump {
                        opcode: JZ,
                        condition: temp,
                        destination: flabel,
                    });
                    self.emit(UnconditionalJump(tlabel));
                }
            }

            ExpressionKind::ProcCall {
                proc_name,
                proc_args,
                ..
            } => {
                let arg_count = proc_args.as_ref().map(|v| v.len()).unwrap_or(0);

                let args: ThinVec<_> = proc_args
                    .into_iter()
                    .flatten()
                    .map(|arg| self.munch_expression(*arg))
                    .collect();
                for (i, temp) in args.into_iter().enumerate() {
                    self.emit(Parameter {
                        nth_param: i + 1,
                        source_temp: temp,
                    });
                }

                let result = self.fresh_local(Ty::BOOL, None);
                self.emit(ProcCall {
                    proc_name,
                    arg_count,
                    result,
                });

                self.emit(ConditionalJump {
                    opcode: JZ,
                    condition: result,
                    destination: flabel,
                });
                self.emit(UnconditionalJump(tlabel));
            }

            _ => {}
        }
    }

    fn fresh_local(&mut self, ty: Ty, name: Option<Symbol>) -> LocalId {
        let local = LocalId::from(self.locals.len());
        self.locals.push(LocalDecl { ty, name });
        local
    }

    fn storage_live(&mut self, local: LocalId) {
        self.scope_locals.top_mut().unwrap().push(local);
        self.emit(Inst::StorageLive(local));
    }

    fn storage_dead(&mut self, depth: usize) {
        let locals: Vec<_> = self
            .scope_locals
            .iter()
            .skip(depth)
            .rev()
            .flat_map(|scope| scope.iter().rev().copied())
            .collect();
        for local in locals {
            self.emit(Inst::StorageDead(local));
        }
    }

    fn fresh_label(&mut self) -> Label {
        let lbl = Label(self.label_counter);
        self.label_counter += 1;
        lbl
    }

    fn emit(&mut self, inst: Inst) {
        self.proc_instructions.push(inst);
    }

    fn emit_label(&mut self, label: Label) {
        self.proc_instructions.push(Inst::LabelDecl(label));
    }

    // Stack helpers

    pub fn current_vars_insert(&mut self, name: Symbol, place: Place) {
        if let Some(current) = self.vars.top_mut() {
            current.insert(name, place);
        }
    }

    fn munch_variable_value(&mut self, name: Symbol, ty: Ty) -> LocalId {
        let destination = self.fresh_local(ty, None);
        let inst = match self.current_var_get(&name) {
            Some(source) => Inst::Load {
                destination,
                source,
            },
            None => Inst::Const {
                destination,
                constant: self.constants[&name],
            },
        };
        self.emit(inst);
        destination
    }

    pub fn current_var_get(&self, name: &Symbol) -> Option<Place> {
        for scope in self.vars.iter().rev() {
            if let Some(t) = scope.get(name) {
                return Some(*t);
            }
        }
        None
    }
}

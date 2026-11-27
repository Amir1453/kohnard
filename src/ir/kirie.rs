#![allow(clippy::upper_case_acronyms)]

use std::fmt;
use std::ops::{Add, Deref, DerefMut};

use thin_vec::ThinVec;
use typed_index_collections::TiVec as IndexVec;

use crate::Symbol;
use crate::frontend::ast;
use crate::ir::BasicBlocks;
use crate::span::Span;
use crate::types::Ty;

#[derive(Clone)]
/// Kohnard Intermediate Representation Interim Edition
/// Represents an entire compilation unit
pub struct Kirie(pub Vec<Declaration>);

#[derive(Clone)]
pub struct Declaration {
    pub kind: DeclKind,
    pub span: Span,
}

#[derive(Clone)]
pub enum DeclKind {
    Const(ConstDecl),
    Fn(FnDecl),
}

#[derive(Clone, Hash, PartialEq)]
pub struct ConstDecl {
    pub name: Symbol,
    pub value: i64,
}

#[derive(Clone)]
pub struct FnDecl {
    pub name: Symbol,
    pub arg_count: u32,
    pub locals: IndexVec<LocalId, LocalDecl>,
    pub instructions: BasicBlocks,
}

pub type InstBlock = ThinVec<Inst>;

#[derive(Copy, Clone, Hash, PartialEq, Default)]
pub enum Inst {
    Const {
        destination: LocalId,
        constant: i64,
    },

    Copi {
        destination: LocalId,
        source: LocalId,
    },

    Borrow {
        destination: LocalId,
        source: Place,
    },

    BorrowMut {
        destination: LocalId,
        source: Place,
    },

    Load {
        destination: LocalId,
        source: Place,
    },

    Store {
        destination: Place,
        source: LocalId,
    },

    StorageLive(LocalId),

    StorageDead(LocalId),

    LabelDecl(Label),

    UnconditionalJump(Label),

    ConditionalJump {
        opcode: JumpOpcode,
        condition: LocalId,
        destination: Label,
    },

    UnaryOperation {
        opcode: UnOp,
        operand: LocalId,
        result: LocalId,
    },

    BinaryOperation {
        opcode: BinOp,
        lhs: LocalId,
        rhs: LocalId,
        result: LocalId,
    },

    Parameter {
        nth_param: usize,
        source_temp: LocalId,
    },

    ProcCall {
        proc_name: Symbol,
        arg_count: usize,
        result: LocalId,
    },

    Return(Option<LocalId>),

    #[default]
    Nop,
}

crate::index::index_type!(LocalId);

impl LocalId {
    pub const RET: Self = Self::new(0);
    pub const L1: Self = Self::new(1);
    pub const L2: Self = Self::new(2);
    pub const L3: Self = Self::new(3);
    pub const L4: Self = Self::new(4);
    pub const L5: Self = Self::new(5);
    pub const L6: Self = Self::new(6);
}

#[derive(Clone, Hash, PartialEq)]
pub struct LocalDecl {
    pub name: Option<Symbol>,
    pub ty: Ty,
}

#[derive(Copy, Clone, Hash, PartialEq)]
pub enum Place {
    Local(LocalId), // storage belonging to a local variable
    Deref(LocalId), // storage reached through a pointer value
}

#[derive(Copy, Clone, PartialEq, Hash, Eq)]
pub struct Label(pub u32);

impl Label {
    pub fn add(self, v: u32) -> Self {
        Self(self.0.add(v))
    }
}

#[derive(Copy, Clone, Hash, PartialEq)]
pub enum JumpOpcode {
    JZ,
    JNZ,
    JL,
    JNL,
    JLE,
    JNLE,
}

#[derive(Copy, Clone, Hash, PartialEq)]
pub enum UnOp {
    NEG,
    NOT,
}

#[derive(Copy, Clone, Hash, PartialEq)]
pub enum BinOp {
    ADD,
    SUB,
    MUL,
    DIV,
    MOD,

    AND,
    OR,
    XOR,
    SHL,
    SHR,
}

impl Kirie {
    pub fn new() -> Self {
        Self(Vec::new())
    }
}

impl Deref for Kirie {
    type Target = Vec<Declaration>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for Kirie {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl fmt::Display for Kirie {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for decl in &self.0 {
            write!(f, "{}", decl)?;
        }
        write!(f, "")
    }
}

impl fmt::Display for Declaration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.kind {
            DeclKind::Const(decl) => write!(f, "{}", decl),
            DeclKind::Fn(decl) => write!(f, "{}", decl),
        }
    }
}

impl ConstDecl {
    pub fn new(name: Symbol, value: i64) -> Self {
        Self { name, value }
    }
}

impl fmt::Display for ConstDecl {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        writeln!(f, "const @{} = {};", self.name, self.value)
    }
}

impl FnDecl {
    pub fn new(
        name: Symbol,
        arg_count: u32,
        locals: IndexVec<LocalId, LocalDecl>,
        instructions: BasicBlocks,
    ) -> Self {
        Self {
            name,
            arg_count,
            locals,
            instructions,
        }
    }
}

impl fmt::Display for FnDecl {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self.arg_count {
            count if count > 0 => {
                let names: Vec<String> = (1..=count)
                    .map(|local| LocalId::new(local).to_string())
                    .collect();
                writeln!(f, "define @{}({}):", self.name, names.join(", "))?;
            }
            _ => writeln!(f, "define @{}():", self.name)?,
        }

        for (id, decl) in self.locals.iter().enumerate() {
            writeln!(f, "   _{}: {}", id, decl.ty)?;
        }

        write!(f, "{}", self.instructions)
    }
}

impl Inst {
    pub fn modifies_temp(&self, temp: &LocalId) -> bool {
        use Inst::*;

        match self {
            Const { destination, .. }
            | Copi { destination, .. }
            | Borrow { destination, .. }
            | BorrowMut { destination, .. }
            | Load { destination, .. }
            | Store {
                destination: Place::Local(destination),
                ..
            }
            | ProcCall {
                result: destination,
                ..
            } => destination == temp,

            UnaryOperation { result, .. } | BinaryOperation { result, .. } => result == temp,

            _ => false,
        }
    }

    /// Should this return Option<Terminator> instead ?
    /// But it cannot, since it Terminator is via BlockIdx.
    /// How about Option<Inst> then ?
    pub fn is_terminator(&self) -> bool {
        use Inst::*;

        matches!(
            self,
            UnconditionalJump(_) | ConditionalJump { .. } | Return(_)
        )
    }
}

impl fmt::Debug for Inst {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self)
    }
}

impl fmt::Display for Inst {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Inst::Const {
                destination,
                constant,
            } => write!(f, "{} = const {}", destination, constant),

            Inst::Copi {
                destination,
                source,
            } => write!(f, "{} = copy {}", destination, source),

            Inst::Borrow {
                destination,
                source,
            } => write!(f, "{} = &{}", destination, source),

            Inst::BorrowMut {
                destination,
                source,
            } => write!(f, "{} = &mut {}", destination, source),

            Inst::Load {
                destination,
                source,
            } => write!(f, "{} = load {}", destination, source),

            Inst::Store {
                destination,
                source,
            } => write!(f, "store {}, {}", destination, source),

            Inst::StorageLive(local) => write!(f, "StorageLive(_{})", u32::from(*local)),

            Inst::StorageDead(local) => write!(f, "StorageDead(_{})", u32::from(*local)),

            Inst::LabelDecl(label) => write!(f, "{}:", label),

            Inst::UnconditionalJump(label) => write!(f, "br label {}", label),

            Inst::ConditionalJump {
                opcode,
                condition,
                destination,
            } => write!(f, "{} {}, {}", opcode, condition, destination),

            Inst::UnaryOperation {
                opcode,
                operand,
                result,
            } => write!(f, "{} = {} {}", result, opcode, operand),

            Inst::BinaryOperation {
                opcode,
                lhs,
                rhs,
                result,
            } => write!(f, "{} = {} {}, {}", result, opcode, lhs, rhs),

            Inst::Parameter {
                nth_param,
                source_temp,
            } => write!(f, "param {}, {}", nth_param, source_temp),

            Inst::ProcCall {
                proc_name,
                arg_count,
                result,
            } => write!(f, "{} = call @{}, {}", result, proc_name, arg_count),

            Inst::Return(tactemp) => match tactemp {
                Some(temp) => write!(f, "ret {}", temp),
                None => write!(f, "ret void"),
            },

            Inst::Nop => write!(f, "nop;"),
        }
    }
}

impl fmt::Display for LocalId {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "_{}", u32::from(*self))
    }
}

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Local(local) => write!(f, "{}", local),
            Self::Deref(pointer) => write!(f, "*{}", pointer),
        }
    }
}

impl fmt::Display for Label {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, ".L{}", self.0)
    }
}

impl From<ast::BinOp> for JumpOpcode {
    fn from(value: ast::BinOp) -> Self {
        use JumpOpcode::*;
        use ast::BinOp::*;
        match value {
            Equal => JZ,
            NEqual => JNZ,
            L => JL,
            LTE => JLE,
            G => JNLE,
            GTE => JNL,
            _ => unreachable!(),
        }
    }
}

impl From<ast::UnOp> for UnOp {
    fn from(value: ast::UnOp) -> Self {
        use UnOp::*;
        use ast::UnOp::*;
        match value {
            Neg => NEG,
            Tilde => NOT,
            _ => unreachable!(),
        }
    }
}

impl From<ast::BinOp> for BinOp {
    fn from(value: ast::BinOp) -> Self {
        use BinOp::*;
        use ast::BinOp::*;
        match value {
            Plus => ADD,
            Minus => SUB,
            Star => MUL,
            Slash => DIV,
            Mod => MOD,
            Ampersand => AND,
            Pipe => OR,
            Caret => XOR,
            LShift => SHL,
            RShift => SHR,
            _ => unreachable!(),
        }
    }
}

impl fmt::Display for JumpOpcode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match self {
            Self::JZ => "jz",
            Self::JNZ => "jnz",
            Self::JL => "jl",
            Self::JNL => "jnl",
            Self::JLE => "jle",
            Self::JNLE => "jnle",
        };
        write!(f, "{}", s)
    }
}

impl fmt::Display for UnOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            Self::NEG => "neg",
            Self::NOT => "not",
        };

        write!(f, "{}", s)
    }
}

impl fmt::Display for BinOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            Self::ADD => "add",
            Self::SUB => "sub",
            Self::MUL => "mul",
            Self::DIV => "div",
            Self::MOD => "mod",
            Self::AND => "and",
            Self::OR => "or",
            Self::XOR => "xor",
            Self::SHL => "shl",
            Self::SHR => "shr",
        };

        write!(f, "{}", s)
    }
}

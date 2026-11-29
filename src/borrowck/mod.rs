mod lexical;
mod nll;

pub trait BorrowChecker {
    fn check(kirie: crate::ir::Kirie);
}

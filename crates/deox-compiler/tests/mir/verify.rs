use deox_compiler::{
    Def, Local, Sig,
    mir::*,
    syntax::{Ty, Value},
    verify::verify,
};
fn block(term: Term) -> Basic {
    Basic {
        term: Some(term),
        ..Basic::default()
    }
}
fn module(blocks: Vec<Basic>) -> Mir {
    Mir {
        sig: Sig {
            name: "main".into(),
            params: vec![],
            ret: Ty::I32,
        },
        locals: vec![Ty::I32],
        blocks,
    }
}
#[test]
fn reject_bad_mir() {
    for bb in [
        Basic::default(),
        block(Term::Return),
        block(Term::Goto(1)),
        block(Term::Branch(Operand::Const(Value::Int(1)), 0, 0)),
        block(Term::Call(Def(1), vec![], Local(0), 0)),
        block(Term::Call(Def(0), vec![], Local(1), 0)),
        block(Term::Call(
            Def(0),
            vec![Operand::Const(Value::Int(1))],
            Local(0),
            0,
        )),
    ] {
        assert!(
            verify(&[module(vec![bb])])
                .unwrap_err()
                .contains("main bb0")
        )
    }
}
#[test]
fn partial_initialization() {
    let mut yes = block(Term::Goto(3));
    yes.assigns.push(Assign(
        Local(0),
        Rvalue::Use(Operand::Const(Value::Int(42))),
    ));
    let m = module(vec![
        block(Term::Branch(Operand::Const(Value::Bool(true)), 2, 1)),
        yes,
        block(Term::Goto(3)),
        block(Term::Return),
    ]);
    assert!(verify(&[m]).unwrap_err().contains("bb3: uninitialized"));
}
#[test]
fn malformed_type_ids_and_moved_reads() {
    let mut m = module(vec![block(Term::Return)]);
    m.locals.push(Ty::Struct(42));
    assert!(verify(&[m]).unwrap_err().contains("invalid record ID"));
    let mut m = module(vec![block(Term::Return)]);
    m.locals.push(Ty::I32);
    let span = deox_compiler::syntax::Span {
        file: 0,
        start: 0,
        end: 1,
    };
    m.blocks[0].assigns = vec![
        Assign(Local(1), Rvalue::Use(Operand::Const(Value::Int(1)))),
        Assign(Local(0), Rvalue::Use(Operand::Move(Local(1), span))),
        Assign(Local(0), Rvalue::Use(Operand::Copy(Local(1)))),
    ];
    assert!(verify(&[m]).is_err());
}

//! Async bodies use ordinary MIR up to drop elaboration. Each concrete body
//! has a private frame and typed constructor, poll, result and await operations.
use crate::{mir::Mir, syntax::*};

pub fn suspends(name: &str) -> bool {
    matches!(name, "yield_now" | "wait_for_wake") || name.starts_with("await.")
}

fn intrinsic(types: &mut Types, name: Name, params: Vec<(Name, Ty)>, ret: Ty) -> Function {
    types.externals.insert(name.0.clone());
    let end = name.1;
    Function {
        trailing: false,
        site: None,
        name,
        params,
        ret,
        constant: false,
        attrs: vec![],
        generics: vec![],
        body: Block {
            stmts: vec![],
            tail: None,
            end,
        },
    }
}

pub fn expand(types: &mut Types, functions: &mut Vec<Function>, bodies: Vec<usize>) -> Result<()> {
    if bodies.is_empty() {
        return Ok(());
    }
    let span = functions[bodies[0]].name.1;
    if let Some(f) = functions.iter().find(|f| {
        matches!(
            f.name.0.as_str(),
            "poll" | "result" | "await" | "yield_now" | "wait_for_wake"
        )
    }) {
        return Err(f.name.1.error("E0701 reserved coroutine operation"));
    }
    for op in ["yield_now", "wait_for_wake"] {
        functions.push(intrinsic(types, Name(op.into(), span), vec![], Ty::Unit));
    }
    for i in bodies {
        let body = &mut functions[i];
        let name = body.name.clone();
        let scalar = body.ret.numeric() || matches!(body.ret, Ty::Unit | Ty::Bool);
        let owned = matches!(body.ret, Ty::Struct(_) | Ty::App(..))
            && !types.exports.contains(&name.0)
            && types.movable(body.ret)
            && !types.references(body.ret);
        if body.trailing
            || body.site.is_some()
            || name.0 == "main"
            || body.constant
            || !body.generics.is_empty()
            || !(scalar || owned)
        {
            return Err(name
                .1
                .error("E0701 expected non-generic async fn with owned movable result (scalar or unit for exports)"));
        }
        let id = types.records.len();
        body.name.0 = format!("resume.{}", name.0);
        types.fixed.insert(id);
        types.coroutines.insert(body.name.0.clone(), id);
        let ret = body.ret;
        let params = body.params.clone();
        types.records.push(Record {
            name: Name(format!("frame.{}", name.0), name.1),
            fields: vec![],
            copy: false,
            hook: None,
            arity: 0,
            enumeration: false,
        });
        let frame = Ty::Struct(id);
        functions.push(intrinsic(types, name.clone(), params, frame));
        let elem = types.intern(frame);
        for (op, mutable, output) in [
            ("poll", true, Ty::Bool),
            ("step", true, Ty::U8),
            ("result", !types.copy(ret), ret),
            ("await", true, ret),
        ] {
            functions.push(intrinsic(
                types,
                Name(format!("{op}.{id}"), name.1),
                vec![(Name("task".into(), name.1), Ty::Ref(elem, mutable))],
                output,
            ));
        }
    }
    Ok(())
}

pub fn layout(module: &[Mir], types: &mut Types) -> Result<()> {
    for m in module {
        let Some(&id) = types.coroutines.get(&m.sig.name) else {
            continue;
        };
        // Projection-only slots live in the allocation or parent field.
        // Preserve MIR indices without embedding duplicate payloads.
        let projected = m.projections(types);
        let r = &mut types.records[id];
        let span = r.name.1;
        r.fields.clear();
        r.fields.push((Name("$state".into(), span), Ty::I32));
        for (i, &t) in m.locals.iter().enumerate() {
            r.fields.push((
                Name(format!("$local{i}"), span),
                if t == Ty::Never || projected[i].is_some() {
                    Ty::Unit
                } else {
                    t
                },
            ));
        }
    }
    if !types.coroutines.is_empty() {
        crate::comptime::validate_layouts(types)?;
    }
    Ok(())
}

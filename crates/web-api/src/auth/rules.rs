//! CEL authorization profile with a static cost ceiling: no loops, arithmetic,
//! regex, allocation-producing functions, or host extensions.
use cel::{
    Context, Program, Value as CelValue,
    common::ast::{Expr, IdedExpr, LiteralValue},
};
use serde_json::Value;

#[derive(Clone, Copy, PartialEq)]
enum Type {
    Bool,
    String,
    Number,
    Null,
    List,
    Map,
    Dynamic,
}
fn compatible(actual: Type, wanted: Type) -> bool {
    actual == wanted || actual == Type::Dynamic
}
fn check(expr: &IdedExpr, depth: usize, nodes: &mut usize) -> Result<Type, &'static str> {
    *nodes += 1;
    if depth > 24 || *nodes > 256 {
        return Err("rule complexity exceeds limit");
    }
    let ty = match &expr.expr {
        Expr::Ident(s) => match s.as_str() {
            "subject" => Type::String,
            "email" => Type::Dynamic,
            "groups" => Type::List,
            "claims" => Type::Map,
            _ => return Err("undeclared rule input"),
        },
        Expr::Literal(v) => match v {
            LiteralValue::Boolean(_) => Type::Bool,
            LiteralValue::String(_) => Type::String,
            LiteralValue::Null => Type::Null,
            LiteralValue::Int(_) | LiteralValue::UInt(_) | LiteralValue::Double(_) => Type::Number,
            _ => return Err("unsupported literal"),
        },
        Expr::Select(s) => {
            if !compatible(check(&s.operand, depth + 1, nodes)?, Type::Map) {
                return Err("field selection requires map");
            }
            if s.test { Type::Bool } else { Type::Dynamic }
        }
        Expr::List(list) => {
            if list.elements.len() > 64 || !list.optional_indices.is_empty() {
                return Err("invalid literal list");
            }
            for child in &list.elements {
                check(child, depth + 1, nodes)?;
            }
            Type::List
        }
        Expr::Call(c) => {
            let mut args = Vec::new();
            if let Some(target) = &c.target {
                args.push(check(target, depth + 1, nodes)?);
            }
            for arg in &c.args {
                args.push(check(arg, depth + 1, nodes)?);
            }
            let member = c.target.is_some();
            match (c.func_name.as_str(), args.as_slice()) {
                ("_&&_" | "_||_", [a, b])
                    if !member && compatible(*a, Type::Bool) && compatible(*b, Type::Bool) =>
                {
                    Type::Bool
                }
                ("!_", [a]) if !member && compatible(*a, Type::Bool) => Type::Bool,
                ("_==_" | "_!=_", [_, _]) if !member => Type::Bool,
                ("_<_" | "_<=_" | "_>_" | "_>=_", [a, b])
                    if !member
                        && ((compatible(*a, Type::String) && compatible(*b, Type::String))
                            || (compatible(*a, Type::Number) && compatible(*b, Type::Number))) =>
                {
                    Type::Bool
                }
                ("@in", [_, b])
                    if !member && (compatible(*b, Type::List) || compatible(*b, Type::Map)) =>
                {
                    Type::Bool
                }
                ("_[_]", [a, b])
                    if !member
                        && ((compatible(*a, Type::Map) && compatible(*b, Type::String))
                            || (compatible(*a, Type::List) && compatible(*b, Type::Number))) =>
                {
                    Type::Dynamic
                }
                ("startsWith" | "endsWith" | "contains", [a, b])
                    if member && compatible(*a, Type::String) && compatible(*b, Type::String) =>
                {
                    Type::Bool
                }
                ("size", [a])
                    if compatible(*a, Type::String)
                        || compatible(*a, Type::List)
                        || compatible(*a, Type::Map) =>
                {
                    Type::Number
                }
                _ => return Err("unsupported function or argument type"),
            }
        }
        _ => return Err("unsupported rule construct"),
    };
    Ok(ty)
}
pub(super) fn compile(rule: &str) -> Result<Program, &'static str> {
    // Bound parser work before parsing, including adversarial nesting/unary chains.
    if rule.is_empty()
        || rule.len() > 4096
        || rule
            .bytes()
            .filter(|c| !c.is_ascii_alphanumeric() && !c.is_ascii_whitespace())
            .count()
            > 256
    {
        return Err("rule size exceeds limit");
    }
    let program = Program::compile(rule).map_err(|_| "invalid CEL syntax")?;
    if check(program.expression(), 0, &mut 0)? != Type::Bool {
        return Err("rule must return boolean");
    }
    Ok(program)
}
pub(super) fn matches(program: &Program, identity: &super::Identity) -> bool {
    let mut context = Context::default();
    if context
        .add_variable("subject", identity.subject.clone())
        .is_err()
        || context
            .add_variable("email", identity.email.clone())
            .is_err()
        || context
            .add_variable("groups", identity.groups.clone())
            .is_err()
        || context
            .add_variable("claims", identity.claims.clone())
            .is_err()
    {
        return false;
    }
    matches!(program.execute(&context), Ok(CelValue::Bool(true)))
}
pub(super) fn bounded_json(value: &Value, depth: usize, nodes: &mut usize) -> bool {
    *nodes += 1;
    if depth > 8 || *nodes > 1024 {
        return false;
    }
    match value {
        Value::String(s) => s.len() <= 2048,
        Value::Array(a) => a.len() <= 128 && a.iter().all(|v| bounded_json(v, depth + 1, nodes)),
        Value::Object(o) => {
            o.len() <= 64
                && o.iter()
                    .all(|(k, v)| k.len() <= 256 && bounded_json(v, depth + 1, nodes))
        }
        _ => true,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn identity() -> super::super::Identity {
        super::super::Identity {
            provider: "p".into(),
            issuer: "https://issuer/".into(),
            subject: "subject".into(),
            email: None,
            groups: vec!["scientists".into()],
            claims: serde_json::json!({"department":{"name":"science"},"https://example/role":"reader"}),
        }
    }
    #[test]
    fn conformance_and_fail_closed_profile() {
        let i = identity();
        for source in [
            "subject == 'subject'",
            "'scientists' in groups",
            "email == null",
            "has(claims.department) && claims.department.name == 'science'",
            "claims['https://example/role'] == 'reader'",
            "true || claims.missing == 1",
            "claims.missing == 1 || true",
            "!(false && claims.missing == 1)",
        ] {
            assert!(matches(&compile(source).unwrap(), &i), "{source}");
        }
        for source in [
            "false",
            "claims.missing == 1",
            "claims.department == true",
            "false || claims.missing == 1",
        ] {
            assert!(!matches(&compile(source).unwrap(), &i), "{source}");
        }
        for source in [
            "subject",
            "'yes'",
            "1",
            "unknown == 1",
            "groups.all(g, true)",
            "subject.matches('.*')",
            "1+1 == 2",
            "subject && true",
            "claims.department",
        ] {
            assert!(compile(source).is_err(), "{source}");
        }
        assert!(compile(&format!("{}true", "!".repeat(4096))).is_err());
    }
}

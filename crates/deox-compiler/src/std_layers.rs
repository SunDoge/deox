// Check declared edges, including unused imports, without putting policy
// checks in the application compiler's hot path.
use std::collections::BTreeMap;

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Layer {
    Core,
    Alloc,
    System,
    Protocol,
}

fn layer(module: &str) -> Layer {
    match module {
        "core" | "ascii" | "utf8" | "math" | "decimal" | "blake3" | "encoding::hex" | "stack"
        | "arena" | "component" | "render" => Layer::Core,
        "iter" | "serde" | "encoding::form" | "encoding::json" | "memory" | "collections"
        | "str" | "fmt" | "path" | "persist" | "ffi" => Layer::Alloc,
        "encoding::json_stream"
        | "io"
        | "fs"
        | "env"
        | "process"
        | "regex"
        | "error"
        | "time"
        | "task"
        | "thread"
        | "sync"
        | "log"
        | "net" => Layer::System,
        "http" | "websocket" | "tls" | "async_http" | "async_net" => Layer::Protocol,
        _ => panic!("classify std::{module} in std_layers.rs"),
    }
}

#[test]
fn standard_library_imports_are_layered_and_acyclic() {
    let mut edges = BTreeMap::new();
    for &name in deox_std::MODULES {
        let owner = layer(name);
        let src = deox_std::bundled(name).unwrap();
        let tokens = crate::lex::lex(src).unwrap_or_else(|e| panic!("{name}: {}", e.1));
        let (_, imports) = crate::imports::scan(&tokens, &mut src.to_string(), 0, "std$")
            .unwrap_or_else(|e| panic!("{name}: {}", e.1));
        let mut deps = vec![];
        for import in imports {
            assert_eq!(import.path[0], "std", "external import in std::{name}");
            let dep = import.path[1..].join("::");
            assert!(
                deox_std::bundled(&dep).is_some(),
                "std::{name} imports missing std::{dep}"
            );
            assert!(
                layer(&dep) <= owner,
                "std::{name} may not import std::{dep}"
            );
            deps.push(dep);
        }
        if matches!(name, "io" | "fmt") {
            deps.push("render".into());
        }
        edges.insert(name, deps);
    }
    while !edges.is_empty() {
        let leaves: Vec<_> = edges
            .iter()
            .filter(|(_, deps)| deps.is_empty())
            .map(|(&n, _)| n)
            .collect();
        assert!(!leaves.is_empty(), "std dependency cycle: {edges:?}");
        for name in &leaves {
            edges.remove(name);
        }
        for deps in edges.values_mut() {
            deps.retain(|d| !leaves.contains(&d.as_str()));
        }
    }
}

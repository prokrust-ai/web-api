#!/usr/bin/env python3
"""Check the published native HTTP contract against the handlers mounted by this component."""
import argparse
import json
from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parents[1]
CONTRACT = "contracts/http/openapi.json"
ROUTERS = [
    ("crates/web-api/src/services.rs", "router_with_placement"),
    ("crates/web-api/src/performance.rs", "routes"),
    ("crates/web-api/src/playground/mod.rs", "routes"),
    ("crates/web-api/src/session.rs", "mount"),
    ("crates/web-api/src/session.rs", "verification_router"),
    ("crates/web-api/src/auth/mod.rs", "mount"),
]


def rust_function(source, name):
    start = re.search(r"^(?P<indent> *)(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn " + re.escape(name) + r"\b", source, re.M)
    if not start:
        raise ValueError(f"missing production router {name}")
    end = source.index("\n" + start["indent"] + "}", start.end())
    return source[start.start():end + len(start["indent"]) + 2]


def routes(read_source):
    result = set()
    for path, function in ROUTERS:
        source = read_source(path)
        body = rust_function(source, function)
        for registration in body.split(".route(")[1:]:
            match = re.match(r'\s*"([^"]+)"\s*,\s*((?:get|post|put|delete|patch)\([^\n]+)', registration)
            if not match:
                raise ValueError(f"unsupported route registration in {function}")
            route, handlers = match.groups()
            methods = re.findall(r'\b(get|post|put|delete|patch)\(', handlers)
            if route.endswith("/{operation}"):
                dispatcher = rust_function(source, "execute")
                handler = rust_function(source, "handle")
                cases = re.findall(r'^        ((?:"[A-Z]\w*"(?: \| )?)+) =>', dispatcher, re.M)
                names = {name for case in cases for name in re.findall(r'"(\w+)"', case)}
                names.update(re.findall(r'if operation == "(\w+)"', handler))
                if not names:
                    raise ValueError("missing capture operations")
                paths = [route.replace("{operation}", name) for name in names]
            else:
                paths = [route]
            result.update((method, path) for method in methods for path in paths)
    return result


def verify_capture_fields(spec, read_source):
    source = read_source("crates/web-api/src/performance.rs")
    start = source.index("struct Input {")
    end = source.index("\n}", start)
    rust_fields = re.findall(r"^    ([a-z_]+):", source[start:end], re.M)
    expected = {re.sub(r"_([a-z])", lambda m: m[1].upper(), field) for field in rust_fields}
    documented = set()
    for path, operations in spec["paths"].items():
        if path.startswith("/prokrust.performance."):
            schema = operations["post"]["requestBody"]["content"]["application/json"]["schema"]
            documented.update(schema["properties"])
    # Download always reads the primary artifact and View always reads the flame graph.
    # The dispatcher's legacy artifact string consequently has no effect.
    expected.discard("artifact")
    if expected != documented:
        raise ValueError(f"native capture request fields differ: {expected ^ documented}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, help="write the portable OpenAPI contract to this file")
    parser.add_argument("--check", action="store_true", help="validate the contract without writing output")
    args = parser.parse_args()
    spec = json.loads((ROOT / CONTRACT).read_text())

    def read_source(path):
        return (ROOT / path).read_text()

    declared = {(method, path) for path, operations in spec["paths"].items() for method in operations}
    verify_capture_fields(spec, read_source)
    actual = routes(read_source)
    if declared != actual:
        sys.exit(f"public HTTP routes differ. Undocumented {sorted(actual-declared)}, unmounted {sorted(declared-actual)}")

    if not args.check:
        data = json.dumps(spec, indent=2, ensure_ascii=False) + "\n"
        if args.output:
            args.output.write_text(data)
        else:
            sys.stdout.write(data)


if __name__ == "__main__":
    main()

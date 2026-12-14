#!/usr/bin/env python3
"""Keep Rust and browser clients on the same reviewed public Buf schemas."""
import json
from pathlib import Path
import re
import tomllib

ROOT = Path(__file__).resolve().parents[1]
BUF = "sparse+https://buf.build/gen/cargo/public/"
CRATES = "registry+https://github.com/rust-lang/crates.io-index"
PROTOCOL = "https://github.com/prokrust-ai/connector-proto"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def check(root):
    pins = json.loads((root / "sdk.lock.json").read_bytes())
    ui = root / "ui"
    browser = json.loads((ui / "package.json").read_bytes())["dependencies"]
    registries = re.findall(r"(?m)^[ \t]*@buf:registry[ \t]*=(.*)$", (ui / ".npmrc").read_text())
    require([value.strip() for value in registries] == ["https://buf.build/gen/npm/v1/"],
            "Use the public npm registry for Buf")
    rust = tomllib.loads((root / "crates/web-api/Cargo.toml").read_text())["dependencies"]
    workspace = tomllib.loads((root / "Cargo.toml").read_text())["workspace"]
    protocol = workspace["dependencies"]["prokrust-connector-proto"]
    rev = protocol.get("rev", "")
    require(protocol.get("git") == PROTOCOL and re.fullmatch("[0-9a-f]{40}", rev) and rev != "0" * 40,
            "Pin connector-proto by its full Git commit")

    generated = {}
    protocols = []
    for package in tomllib.loads((root / "Cargo.lock").read_text())["package"]:
        origin = package.get("source")
        name = package["name"]
        if name == "prokrust-connector-proto":
            protocols.append((origin, "=" + package["version"]))
        elif origin == BUF:
            require(name not in generated, "More than one revision of a generated client")
            generated[name] = package["version"]
        else:
            require(origin in (None, CRATES), "Unexpected Cargo source")
    require(protocols == [(f"git+{PROTOCOL}?rev={rev}#{rev}", protocol.get("version"))],
            "Connector protocol source, commit or version mismatch")

    for module in ("control", "connector"):
        require(pins[module]["module"] == f"buf.build/prokrust/{module}", "Unexpected Buf module")
        commit = pins[module]["commit"]
        require(re.fullmatch("[0-9a-f]{32}", commit), "Invalid schema commit")
        versions = []
        for alias, generator in (("proto_sdk", "anthropics_buffa"), ("connect_sdk", "connectrpc_rust")):
            name = f"prokrust_{module}_{generator}"
            version = generated.pop(name)
            if module == "control":
                dep = rust[alias]
                require(dep["package"] == name and dep["registry-index"] == BUF
                        and dep["version"] == "=" + version, "Rust control client pin mismatch")
            versions.append(version)
        if module == "control":
            versions.append(browser["@buf/prokrust_control.bufbuild_es"])
        for version in versions:
            require(re.fullmatch(r"\d+\.\d+\.\d+-\d{14}-" + commit[:12] + r"\.\d+", version),
                    f"{module} client built from a different schema revision")
    require(not generated, "Unexpected generated client")


if __name__ == "__main__":
    check(ROOT)
    print("Public API, browser and connector protocol pins verified")

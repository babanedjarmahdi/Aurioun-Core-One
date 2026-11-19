"""Write a component.json from a compact spec (keeps the many tool manifests consistent).

    python tools/make_manifest.py SPEC.json   (or import and call write())
"""

import json
import os
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OBJ = {"type": "object"}


def write(spec):
    caps = []
    for c in spec["capabilities"]:
        caps.append({"name": c["name"], "description": c["description"], "languages": c.get("languages", []),
                     "input_schema": c.get("input", OBJ), "output_schema": c.get("output", OBJ), **({"routing": c["routing"]} if "routing" in c else {})})
    m = {"id": spec["id"], "version": spec["version"], "kind": spec["kind"], "description": spec["description"], "protocol": 1,
         "entrypoint": {"command": f"bin/{spec.get('bin', spec['id'])}", "args": []},
         "capabilities": caps, "dependencies": {"components": spec.get("components", []), "packages": spec.get("packages", [])},
         "runtime": {"language": "rust", "requires": "native"}, "hardware": {"arch": ["x86_64"], "cpu_features": ["sse2"], "gpu": "none"},
         "memory": {"idle_mb": spec.get("idle_mb", 3), "loaded_mb": spec.get("loaded_mb", 12), "measured": False},
         "execution_modes": ["process"], "concurrency": 1, "compatibility": {"core": ">=0.1", "os": ["windows"]},
         "health": {"startup_timeout_ms": 5000, "invoke_timeout_ms": spec.get("timeout_ms", 30000), "idle_unload_s": spec.get("idle_unload_s", 900)},
         "errors": {"on_crash": "restart", "max_restarts": 3}, "permissions": spec.get("permissions", []), "persistent": spec.get("persistent", False)}
    d = os.path.join(ROOT, "experts", spec["id"], spec["version"])
    os.makedirs(d, exist_ok=True)
    with open(os.path.join(d, "component.json"), "w", encoding="utf-8", newline="\n") as f:
        f.write(json.dumps(m, ensure_ascii=False, indent=2) + "\n")
    with open(os.path.join(ROOT, "experts", spec["id"], "ACTIVE"), "w", newline="") as f:
        f.write(spec["version"])
    return d


if __name__ == "__main__":
    print(write(json.load(open(sys.argv[1], encoding="utf-8"))))

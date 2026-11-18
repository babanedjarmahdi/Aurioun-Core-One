"""Build / refresh the graphify code graph for this project (code only: AST, no LLM, no key).

    <graphify python> tools/graphify_build.py

Writes graphify-out/graph.json and GRAPH_REPORT.md (git-ignored). Query it with
`graphify query "<question>"` from the project root.
"""

import json
import os
from pathlib import Path

from graphify.analyze import god_nodes, suggest_questions, surprising_connections
from graphify.build import build_from_json
from graphify.cluster import cluster, score_all
from graphify.detect import detect
from graphify.export import to_json
from graphify.extract import collect_files, extract
from graphify.report import generate

ROOT = Path(__file__).resolve().parents[1]
os.chdir(ROOT)
SKIP = ("target", ".venv-experts", "models-src", "data", "dist", "node_modules", "graphify-out", ".git")

Path("graphify-out").mkdir(exist_ok=True)
det = detect(Path("."))
code = []
for f in det["files"].get("code", []):
    p = Path(f)
    if any(part in SKIP for part in p.parts):
        continue
    code.extend(collect_files(p) if p.is_dir() else [p])
ast = extract(code, cache_root=Path("."), root=Path("."))
ast.setdefault("hyperedges", [])
G = build_from_json(ast, root=".", directed=False)
comm = cluster(G)
coh = score_all(G, comm)
labels = {c: f"Community {c}" for c in comm}
gods = god_nodes(G)
sur = surprising_connections(G, comm)
q = suggest_questions(G, comm, labels)
to_json(G, comm, "graphify-out/graph.json")
Path("graphify-out/GRAPH_REPORT.md").write_text(
    generate(G, comm, coh, labels, gods, sur, det, {"input": 0, "output": 0}, ".", suggested_questions=q), encoding="utf-8")
print(json.dumps({"files": len(code), "nodes": G.number_of_nodes(), "edges": G.number_of_edges(), "communities": len(comm),
                  "top": [g["label"] for g in gods[:8]]}))

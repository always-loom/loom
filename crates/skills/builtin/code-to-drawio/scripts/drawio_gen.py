#!/usr/bin/env python3
"""Render spesifikasi flowchart JSON menjadi file .drawio (mxGraph XML).

Dipakai oleh skill `code-to-drawio`. Tanpa dependency pihak ketiga.

Pemakaian:
    python3 drawio_gen.py spec.json output.drawio
    python3 drawio_gen.py spec.json            # tulis ke stdout
    python3 drawio_gen.py --check spec.json    # hanya validasi spec

Spec JSON: lihat references/mxgraph-format.md dan examples/faktorial.json.
"""

import argparse
import json
import sys
import xml.etree.ElementTree as ET
from datetime import datetime, timezone

# ---------------------------------------------------------------- style ---- #

DEFAULT_EDGE_STYLE = (
    "edgeStyle=orthogonalEdgeStyle;rounded=0;orthogonalLoop=1;"
    "jettySize=auto;html=1;endArrow=block;endFill=1;endSize=8;"
)
DASHED_EDGE_STYLE = DEFAULT_EDGE_STYLE + "dashed=1;"

SHAPES = {
    "terminator": (
        "ellipse;whiteSpace=wrap;html=1;fillColor=#d5e8d4;strokeColor=#82b366;"
    ),
    "start": (
        "ellipse;whiteSpace=wrap;html=1;fillColor=#d5e8d4;strokeColor=#82b366;"
    ),
    "end": (
        "ellipse;whiteSpace=wrap;html=1;fillColor=#f8cecc;strokeColor=#b85450;"
    ),
    "process": (
        "rounded=0;whiteSpace=wrap;html=1;fillColor=#dae8fc;strokeColor=#6c8ebf;"
    ),
    "decision": (
        "rhombus;whiteSpace=wrap;html=1;fillColor=#fff2cc;strokeColor=#d6b656;"
    ),
    "io": (
        "shape=parallelogram;perimeter=parallelogramPerimeter;whiteSpace=wrap;"
        "html=1;fixedSize=1;fillColor=#e1d5e7;strokeColor=#9673a6;"
    ),
    "data": (
        "shape=cylinder3;whiteSpace=wrap;html=1;boundedLbl=1;backgroundOutline=1;"
        "size=15;fillColor=#f5f5f5;strokeColor=#666666;"
    ),
    "subroutine": (
        "rounded=0;whiteSpace=wrap;html=1;fillColor=#ffe6cc;strokeColor=#d79b00;"
    ),
    "function": (
        "rounded=0;whiteSpace=wrap;html=1;fillColor=#ffe6cc;strokeColor=#d79b00;"
    ),
    "note": (
        "shape=note;whiteSpace=wrap;html=1;backgroundOutline=1;darkOpacity=0.05;"
        "darkOpacity2=0.1;fillColor=#fffde7;strokeColor=#c8b34a;"
    ),
}


# ------------------------------------------------------------- helpers ---- #

class SpecError(Exception):
    pass


def indent_xml(elem, level=0):
    """Indentasi manual agar output rapi di semua versi Python."""
    pad = "\n" + level * "  "
    if len(elem):
        if not elem.text or not elem.text.strip():
            elem.text = pad + "  "
        for child in elem:
            indent_xml(child, level + 1)
        if not child.tail or not child.tail.strip():
            child.tail = pad
    if level and (not elem.tail or not elem.tail.strip()):
        elem.tail = pad


def add_cell(parent, cell_id, value, style, vertex=None, edge=None,
             node_parent="1", source=None, target=None):
    attrs = {"id": cell_id, "value": value or ""}
    if style:
        attrs["style"] = style
    if vertex is not None:
        attrs["vertex"] = "1" if vertex else "0"
    if edge is not None:
        attrs["edge"] = "1" if edge else "0"
    attrs["parent"] = node_parent
    if source:
        attrs["source"] = source
    if target:
        attrs["target"] = target
    return ET.SubElement(parent, "mxCell", attrs)


def validate_page(page, index):
    where = f"pages[{index}]"
    if not isinstance(page, dict):
        raise SpecError(f"{where} harus berupa objek")
    nodes = page.get("nodes", [])
    edges = page.get("edges", [])
    if not isinstance(nodes, list) or not isinstance(edges, list):
        raise SpecError(f"{where}: nodes dan edges harus array")

    ids = []
    for i, node in enumerate(nodes):
        if not isinstance(node, dict):
            raise SpecError(f"{where}.nodes[{i}] harus objek")
        nid = node.get("id")
        if not nid:
            raise SpecError(f"{where}.nodes[{i}] belum punya 'id'")
        if nid in ids:
            raise SpecError(f"{where}: id node duplikat: {nid!r}")
        ids.append(nid)
        if node.get("shape", "process") not in SHAPES:
            raise SpecError(
                f"{where}.nodes[{i}]: shape {node.get('shape')!r} tidak dikenal. "
                f"Pilihan: {', '.join(sorted(SHAPES))}"
            )
        for key in ("x", "y", "w", "h"):
            if key not in node:
                raise SpecError(f"{where}.nodes[{i}] belum punya '{key}'")

    known = set(ids)
    for i, edge in enumerate(edges):
        if not isinstance(edge, dict):
            raise SpecError(f"{where}.edges[{i}] harus objek")
        src, dst = edge.get("from"), edge.get("to")
        if not src or not dst:
            raise SpecError(f"{where}.edges[{i}] butuh 'from' dan 'to'")
        if src not in known:
            raise SpecError(f"{where}.edges[{i}]: 'from' tidak dikenal: {src!r}")
        if dst not in known:
            raise SpecError(f"{where}.edges[{i}]: 'to' tidak dikenal: {dst!r}")

    return nodes, edges


def build_diagram(root, page, index, title):
    nodes, edges = validate_page(page, index)
    name = page.get("name") or f"Page-{index + 1}"

    diagram = ET.SubElement(
        root, "diagram",
        {"id": f"diagram-{index + 1}", "name": str(name)},
    )
    model = ET.SubElement(diagram, "mxGraphModel", {
        "dx": "1420", "dy": "820", "grid": "1", "gridSize": "10",
        "guides": "1", "tooltips": "1", "connect": "1", "arrows": "1",
        "fold": "1", "page": "1", "pageScale": "1",
        "pageWidth": "1100", "pageHeight": "1600", "math": "0", "shadow": "0",
    })
    tree = ET.SubElement(model, "root")
    ET.SubElement(tree, "mxCell", {"id": "0"})
    ET.SubElement(tree, "mxCell", {"id": "1", "parent": "0"})

    # --- node / vertex ---
    for i, node in enumerate(nodes):
        shape = node.get("shape", "process")
        style = node.get("style") or SHAPES[shape]
        cell = add_cell(
            tree,
            node["id"],
            node.get("label", ""),
            style,
            vertex=True,
        )
        ET.SubElement(cell, "mxGeometry", {
            "x": str(node["x"]), "y": str(node["y"]),
            "width": str(node["w"]), "height": str(node["h"]),
            "as": "geometry",
        })

    # --- edge ---
    for i, edge in enumerate(edges):
        if edge.get("dashed"):
            style = DASHED_EDGE_STYLE
        else:
            style = edge.get("style") or DEFAULT_EDGE_STYLE
        if edge.get("exitX") is not None:
            style += f"exitX={edge['exitX']};exitY={edge.get('exitY', 0.5)};"
        if edge.get("entryX") is not None:
            style += f"entryX={edge['entryX']};entryY={edge.get('entryY', 0.5)};"
        if edge.get("label"):
            style += "labelBackgroundColor=#ffffff;"

        cell = add_cell(
            tree,
            f"edge-{i + 1}",
            edge.get("label", ""),
            style,
            edge=True,
            source=edge["from"],
            target=edge["to"],
        )
        geom = ET.SubElement(cell, "mxGeometry", {"relative": "1", "as": "geometry"})
        pts = edge.get("points") or []
        if pts:
            arr = ET.SubElement(geom, "Array", {"as": "points"})
            for pt in pts:
                if not isinstance(pt, (list, tuple)) or len(pt) != 2:
                    raise SpecError(
                        f"{name}.edges[{i}]: 'points' harus array of [x, y]"
                    )
                ET.SubElement(arr, "mxPoint", {"x": str(pt[0]), "y": str(pt[1])})

    return len(nodes), len(edges)


def build(spec):
    if not isinstance(spec, dict):
        raise SpecError("Spec root harus berupa objek JSON")

    pages = spec.get("pages")
    if pages is None:
        pages = [{"name": spec.get("title", "Flowchart"),
                  "nodes": spec.get("nodes", []),
                  "edges": spec.get("edges", [])}]
    if not isinstance(pages, list) or not pages:
        raise SpecError("Spec butuh 'pages' array minimal satu halaman")

    modified = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.000Z")
    mxfile = ET.Element("mxfile", {
        "host": "app.diagrams.net",
        "modified": modified,
        "agent": "code-to-drawio-skill",
        "version": "24.7.17",
        "type": "device",
    })
    counts = []
    for i, page in enumerate(pages):
        counts.append(build_diagram(mxfile, page, i, spec.get("title", "Flowchart")))

    indent_xml(mxfile)
    return ET.tostring(mxfile, encoding="unicode", xml_declaration=False), counts


# ----------------------------------------------------------------- main --- #

def main():
    parser = argparse.ArgumentParser(description="JSON spec -> file .drawio")
    parser.add_argument("spec", help="path ke file spec JSON")
    parser.add_argument("output", nargs="?", help="path output .drawio (default: stdout)")
    parser.add_argument("--check", action="store_true", help="hanya validasi, tidak menulis")
    args = parser.parse_args()

    try:
        with open(args.spec, "r", encoding="utf-8") as fh:
            spec = json.load(fh)
        xml, counts = build(spec)
    except (OSError, json.JSONDecodeError, SpecError) as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        return 1

    total_nodes = sum(c[0] for c in counts)
    total_edges = sum(c[1] for c in counts)

    if args.check:
        print(f"OK: {len(counts)} halaman, {total_nodes} node, {total_edges} edge")
        return 0

    if args.output:
        with open(args.output, "w", encoding="utf-8") as fh:
            fh.write('<?xml version="1.0" encoding="UTF-8"?>\n')
            fh.write(xml)
            fh.write("\n")
        # Verifikasi akhir: XML harus bisa di-parse sebelum dinyatakan sukses.
        try:
            ET.parse(args.output)
        except ET.ParseError as exc:
            print(f"ERROR: output gagal di-parse: {exc}", file=sys.stderr)
            return 1
        print(
            f"OK: {args.output} — {len(counts)} halaman, "
            f"{total_nodes} node, {total_edges} edge"
        )
    else:
        sys.stdout.write('<?xml version="1.0" encoding="UTF-8"?>\n')
        sys.stdout.write(xml)
        sys.stdout.write("\n")

    return 0


if __name__ == "__main__":
    raise SystemExit(main())

"""Makes native-names.txt for larp's Script Hook VI host from ScriptHook VI's NativeDB.

Usage: python make-native-names.py <native_table_full.json> [out]

The table is modpapi/scripthook-vi's nativedb/db/<build>/native_table_full.json (CC BY 4.0).
Each line out is `id rva name confidence`. Natives the table marks `deny` (they crash the
game on purpose) are left out. The output is made from the game: it stays on your machine.
"""

import json
import sys
from pathlib import Path


def main() -> int:
    if len(sys.argv) < 2:
        print(__doc__)
        return 2
    src = Path(sys.argv[1])
    out = Path(sys.argv[2]) if len(sys.argv) > 2 else Path(__file__).with_name("native-names.txt")
    table = json.loads(src.read_text(encoding="utf-8"))
    build = table.get("build", {})
    lines = [
        "# native id, handler rva, name, confidence: from ScriptHook VI's NativeDB "
        f"(modpapi/scripthook-vi, CC BY 4.0), build {build.get('pe_timestamp')} ({build.get('version')})",
    ]
    left_out = 0
    for name, n in sorted(table["natives"].items()):
        if n.get("deny"):
            left_out += 1
            continue
        lines.append(f"{int(n['id'], 16):016X} {int(n['rva'], 16):X} {name} {n.get('confidence', '?')}")
    out.write_text("\n".join(lines) + "\n", encoding="utf-8")
    print(f"{len(lines) - 1} natives to {out} ({left_out} denied left out)")
    return 0


if __name__ == "__main__":
    sys.exit(main())

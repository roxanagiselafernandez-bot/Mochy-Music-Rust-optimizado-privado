"""Compara dos grabaciones del test record_every_effect, muestra por muestra.

uso: python compare-audio.py <carpeta-antes> <carpeta-despues>
Con una sola carpeta, imprime el registro: nivel, pico y huella de cada efecto.
"""
import hashlib, math, struct, sys
from pathlib import Path


def read(path):
    raw = path.read_bytes()
    return raw, struct.unpack(f"<{len(raw) // 4}f", raw)


def db(x):
    return 20 * math.log10(x) if x > 0 else float("-inf")


before = Path(sys.argv[1])
after = Path(sys.argv[2]) if len(sys.argv) > 2 else None
files = sorted(before.glob("*.f32"))
assert files, f"no hay grabaciones en {before}"
for f in files:
    raw, a = read(f)
    rms = math.sqrt(sum(x * x for x in a) / len(a))
    line = f"{f.stem:16} nivel {db(rms):7.2f} dB  pico {db(max(map(abs, a))):6.2f} dB  huella {hashlib.sha256(raw).hexdigest()[:16]}"
    if after:
        raw2, b = read(after / f.name)
        assert len(a) == len(b), f"{f.stem}: largo distinto"
        off = math.sqrt(sum((x - y) ** 2 for x, y in zip(a, b)) / len(a))
        line += "  IDENTICO" if raw == raw2 else f"  diferencia {db(off / rms):.1f} dB"
    print(line)

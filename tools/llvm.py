"""COFF driver used when lite is built without a standalone llc."""

import sys
from pathlib import Path

TRIPLE = "x86_64-pc-windows-msvc"


def compile_ir(source, dest, packages):
    sys.path.insert(0, str(packages))
    import llvmlite
    import llvmlite.binding as llvm

    if llvmlite.__version__ != "0.46.0" or llvm.llvm_version_info != (20, 1, 8):
        raise RuntimeError("expected llvmlite 0.46.0 with LLVM 20.1.8")
    llvm.initialize_native_target()
    llvm.initialize_native_asmprinter()
    # llvmlite's jitdefault would forcibly append -elf on Windows.
    machine = llvm.Target.from_triple(TRIPLE).create_target_machine(opt=2, codemodel="default")
    module = llvm.parse_assembly(source.read_text(encoding="utf-8"))
    module.triple = TRIPLE
    module.data_layout = str(machine.target_data)
    module.verify()
    data = machine.emit_object(module)
    if data[:2] != b"\x64\x86":
        raise ValueError("expected x86-64 COFF")
    dest.write_bytes(data)


if __name__ == "__main__":
    root = Path(sys.argv[3]) if len(sys.argv) > 3 else Path(__file__).resolve().parents[1] / "target" / "llvm"
    compile_ir(Path(sys.argv[1]), Path(sys.argv[2]), root)

"""Assemble the reviewed, versioned evidence index from the independent logs.

Input is a local review manifest, not a replacement for CI or for the judges.
No report is generated on an incomplete stage, missing evidence or failed check.
"""
import argparse
from pathlib import Path
import re
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from archives import (ROOT, VERSION, KIT, SAMPLES, PROGRAMS, compare, digest, describe_file,
                      docs, member, read_json, require, save)
from seal import ALL, EXPERIMENTS, STAGES, SHARED, historical, review_checks, verify_results

# Per-item record sets. A shared suite does not turn an unexecuted case into a pass.
# The individual programs retain their own ordered subcheck inventories.
ROWS = {
    "A01": ("old launch baseline", "核实两份上版 ZIP、五目标、平台输入和原命令。历史五目标基线单列。"),
    "A02": ("launch controls C1 guards", "只解出旧 native 和批准输入。保留首次启动、错锁、换程序及平台库拒绝记录。"),
    "A03": ("launch C1 C2 C3", "三代从原文生成内嵌表，核对八个成员、隐式 option、表原文、ABI、编码与成员反例。"),
    "A04": ("baseline controls C1 C2 C3 vo", "核验实际执行者、文件访问和禁用输入。隔离受验进程与参考侧。"),
    "A05": ("old baseline controls judges", "对漏项、重复、错因、伪造结果、数据漂移及程序行为执行负控。"),
    "A06": ("C1 public vo", "C0 在冻结工程中单目标生成完整入口，分别检查版本、帮助与实际输出。"),
    "A07": ("C1 public qc workspace", "对照文件、工程、缺失输入、无效字节、无 LLVM 检查和多目标覆盖。"),
    "A08": ("public qc vo", "参数、退出码、文本、版本、诊断字节位置与 Unicode 边界通过。"),
    "A09": ("public driver edits", "独立执行当轮产物，观察 42 → 43 → 42 及比较条件改变后的 22。错误源码无成功输出。"),
    "A10": ("protocol C1 C2 C3", "逐目标与合并工程核对事件、覆盖和仅单入口损坏的反例。"),
    "A11": ("workspace core public vx", "核对目录与文件身份、覆盖层、跨会话误用、取消和候选隔离。"),
    "A12": ("core protocol", "分别破坏独立副本的发射层与公共语义层，检查真实受影响的入口。"),
    "A13": ("launch driver vo transition", "核对工具选择、show 只读、显式锁升级、工具替换和平台依赖失配。"),
    "A14": ("driver Replay C2 C3", "六目标均由完整入口调度，核对串行、并发、失败回收及实际重叠。"),
    "A15": ("core abi hot language C2 C3", "检查验证凭据、非法 MIR、调用 ABI、GC、借用、移交、清理和静态字符串热路径。"),
    "A16": ("driver C2 C3 Replay", "核实冷建、热命中、等长改动、工具和选项失效、损坏及自举禁用缓存。"),
    "A17": ("matrix language", "分别复核 LLD、MSVC 和三档优化、调试行号及不配对的符号负例。"),
    "A18": ("driver reject paths", "验证旧代保留、迟到任务、清单与链接故障、附件回滚和资源清理。"),
    "A19": ("history protocol qc vo abi", "校验历史投影、名称和类型逐条事件、汇总，以及检查、接口与 MIR。"),
    "A20": ("vo clients equivalent protocol", "声明、引用、作用域、模块、契约和实际分派与独立位置预期一致。"),
    "A21": ("vo qc public clients equivalent", "核对批量样例、类型实参、捕获、诊断因果路径、旧引用与受阻事实。"),
    "A22": ("core public vo vx", "三问共享一次读取、解析、分析，处理四个正文，4 KiB 含 LF 分页无重漏。取消后重新分析。"),
    "A23": ("vo clients equivalent old", "复核冻结客户端和协议迁移。原始失败原样单列，内部表示差异另作独立等价验证。"),
    "A24": ("vo edits ef maintenance", "三处改名、候选、未编辑调用点、影响分析和验证范围通过。另执行修改后的程序。"),
    "A25": ("rollback edits ef vo transition", "核验授权、错计划、物理路径保护、并发变化、部分失败及按文件恢复。"),
    "A26": ("maintenance vx ci", "仓库与 CI 运行显式候选。保存旧答案重放与新增维护任务的局部依据和整体复核。"),
    "A27": ("C1 guards controls", "C0 重新生成准备程序、标准库表和六目标，独立核对所有入口、平台和审计记录。"),
    "A28": ("C2 C3 guards controls", "按已核实父代身份生成临时锁，完整入口无跨阶段缓存地构建相同输入。"),
    "A29": ("C2 C3 Replay comparison package", "对照原始 IR、对象、实例、EXE 及两套确定性 ZIP。map 与 PDB 另测。"),
    "A30": ("language hand numeric history protocol clients equivalent matrix abi vo hot", "两代分别对照独立验收集。原手写裁判首个 Rust 符号名匹配失败单列，按实例和真实 ABI 对全部 139 项独立复核。"),
    "A31": ("First Second Restore variant probes", "两处独立比较变体均改变一参数等值边界，另外两组不变。还原源码后复建并恢复行为。"),
    "A32": ("diff judges", "按冻结输入复核差分、变形、缩减、重放与裁判错误注入。"),
    "A33": ("performance matrix ci hot", "比较同机的冷、热、编辑、查询、内存与大小，复查异常。历史、运行库和文档检查分别记录。"),
    "A34": ("package transition", "核对开发包、九个样例、工具、源码、许可、校验单，在中文与空格路径解压重建运行。"),
    "A35": ("Unpack Next transition guards comparison", "解包复建通过，兼容探针能区分下一代。整版回退与再前进保持用户源码。"),
    "A36": ("package ci guards review", "核实候选、两份包、版本、源码链接、所有索引及 Git 清点。单独授权的外部操作未执行。"),
    "X01": ("vx", "有限重算与独立分析对照，不作为跨编辑缓存保证。"),
    "X02": ("vx", "复核标准库接口、自举模块、指定拒绝原因、陷阱与错误实现。"),
    "X03": ("vx", "复核编辑版本、字节坐标、迟到响应和分段输入边界。"),
}


def relative(path):
    return path.resolve(strict=True).relative_to(ROOT).as_posix()


def described(paths):
    return {relative(p): describe_file(p) for p in sorted(set(paths))}


def judges(chain):
    chosen = {}
    groups = {}
    for stage in ("C1", "C2", "C3"):
        chosen[stage] = {}
        modes = ({"core", "public", "numeric", "qc", "reject", "vx", "driver", "ef", "paths"} if stage == "C1"
                 else set(SHARED) | {"clients"})
        folder = ROOT / "target/v07/G/judges" / chain.name / stage
        for mode in sorted(modes):
            valid = []
            for path in folder.glob(mode + "-*/record.json"):
                rec = read_json(path)
                if rec["status"] == "passed" or (mode == "clients" and rec.get("client_counts")) or (
                        mode == "language" and rec.get("report") and rec.get("exit") == 1):
                    valid.append((rec["end_ns"], path, rec))
            require(valid, f"no completed judge for {stage} {mode}")
            # Repeat runs are distinct attempts. Only one complete run per
            # identity enters the index; retained attempts stay in their roots.
            _, path, result = max(valid)
            chosen[stage][mode] = relative(path)
            files = groups.setdefault(mode, [])
            files.append(path)
            if result.get("report"):
                report = member(ROOT, result["report"])
                files.append(report)
                doc = read_json(report)
                if mode == "vo":
                    require(doc["state"] == "passed" and all(r["status"] == "passed" for r in doc["cases"]), report)
                if mode == "vx":
                    require(doc["status"] == "passed" and doc["groups"] == dict(a26=True, x01=True, x02=True, x03=True), report)
                for name in ("clients.json", "comparison.json", "equivalent.json", "trial.diff", "measurements.json"):
                    if (report.parent / name).is_file():
                        files.append(report.parent / name)
            if result.get("proof"):
                files.extend(member(ROOT, p) for p in result["proof"])
    return chosen, groups


def assemble(spec):
    chain, pack = (member(ROOT, spec[name]).parent for name in ("manifest", "package"))
    checks = member(ROOT, spec["checks"])
    source = digest(chain / "input.json")
    require(source == spec["source"], "wrong independent source digest")
    files = docs.source_files()
    fingerprint = docs.fingerprint(files)
    package = read_json(pack / "archives.json")
    require(package["status"] == "passed" and package["source"] == source and package["audit"]
            and package["copies"]["C2"] == package["copies"]["C3"], "archive comparison")
    packages = {name: relative(pack / "C2" / name) for name in (KIT, SAMPLES)}
    copies = {name: relative(pack / "C3" / name) for name in (KIT, SAMPLES)}
    samples = {}
    for name in PROGRAMS:
        app = Path(read_json(pack / "C2/examples" / name / "build/stdout")["output"])
        samples[name] = relative(app)
        compare(app, Path(package["samples"]) / (name + ".exe"))
    chosen, groups = judges(chain)
    base = dict(version=VERSION, source=source, sources_sha256=fingerprint, historical=historical(),
                manifest=spec["manifest"], checks=spec["checks"], judges=chosen, programs=samples,
                stages={key: digest(chain / key / "record.json") for key in STAGES},
                archives={k: describe_file(member(ROOT, p)) for k, p in packages.items()}, reproduced=copies)
    base["summaries"] = review_checks(checks, fingerprint, read_json(chain / "C2/record.json")["install"])
    base["clients"] = verify_results(base)
    for key in STAGES:
        groups[key] = [chain / key / "record.json", chain / "audit" / key / "result.json"]
    groups["ci"] = [checks, checks.parent / "events-current.json"]
    groups["guards"] = [chain / "guards/result.json", chain / "guards/cases.json"]
    require(read_json(groups["guards"][0])["controls"] == 14, "missing guards")
    groups["package"] = [pack / "archives.json"]
    for name, paths in spec["additional"].items():
        require(name not in groups and paths, "duplicate or empty group " + name)
        groups[name] = [member(ROOT, p) for p in paths]
    require(read_json(groups["transition"][0])["pins"][VERSION] == base["archives"][KIT]["sha256"]
            and read_json(groups["transition"][0])["status"] == "passed", "wrong transition kit")
    matrix = {}
    for line in (ROOT / "docs/design/v0.7.0/acceptance.md").read_text("utf-8").splitlines():
        m = re.match(r"^\| ([AX]\d\d) \| (.*) \| (.*) \|$", line)
        if m:
            require(m[1] not in matrix, "duplicate acceptance row")
            matrix[m[1]] = f"{m[2]} / {m[3]}"
    require(set(matrix) == set(ROWS) == ALL | EXPERIMENTS, "wrong acceptance rows")
    index = dict(version=VERSION, source=source, stages=base["stages"], archives=base["archives"],
                 items={}, experiments={}, clients=base["clients"], failures=spec["retained_attempts"])
    for number, (names, outcome) in ROWS.items():
        names = names.split()
        paths = [path for name in names for path in groups[name]]
        entry = dict(status="passed", inputs="S sha256:" + source, expected=matrix[number], actual=outcome,
                     command=" / ".join(spec["commands"][name] for name in names),
                     records=described(paths))
        index["items" if number[0] == "A" else "experiments"][number] = entry
    return dict(baseline=base, evidence=index, packages=packages)


if __name__ == "__main__":
    p = argparse.ArgumentParser(allow_abbrev=False)
    p.add_argument("review", type=Path)
    p.add_argument("out", type=Path)
    args = p.parse_args()
    require(not args.out.exists(), "existing review output")
    save(args.out, assemble(read_json(args.review)))

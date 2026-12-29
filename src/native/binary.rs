//! Read only the COFF, PE32+ and MSF fields needed at stage boundaries.
//! No casts to platform structures or unchecked file-supplied offsets.
use super::Options;
use serde_json::{Value, json};
use std::collections::BTreeSet;

type Check<T> = Result<T, &'static str>;

fn part(bytes: &[u8], start: usize, len: usize) -> Check<&[u8]> {
    bytes
        .get(start..)
        .and_then(|s| s.get(..len))
        .ok_or("原生产物截断或偏移越界")
}

fn word(bytes: &[u8], pos: usize) -> Check<usize> {
    Ok(u16::from_le_bytes(part(bytes, pos, 2)?.try_into().unwrap()) as usize)
}

fn dword(bytes: &[u8], pos: usize) -> Check<usize> {
    Ok(u32::from_le_bytes(part(bytes, pos, 4)?.try_into().unwrap()) as usize)
}

fn lines(section: &[u8]) -> Check<usize> {
    if dword(section, 0)? != 4 {
        return Err("CodeView 签名错误");
    }
    let mut cursor = 4;
    let mut count = 0;
    while cursor < section.len() {
        let kind = dword(section, cursor)?;
        let len = dword(section, cursor + 4)?;
        let data = part(section, cursor + 8, len)?;
        if kind == 0xf2 && data.len() >= 32 && dword(data, 16)? > 0 {
            count += 1;
        }
        cursor += 8 + len.next_multiple_of(4);
    }
    Ok(count)
}

pub(super) fn object(bytes: &[u8], opts: &Options) -> Check<Value> {
    if word(bytes, 0)? != 0x8664 || word(bytes, 16)? != 0 {
        return Err("需要 Windows AMD64 COFF 对象");
    }
    let sections = part(bytes, 20, word(bytes, 2)? * 40)?;
    let offset = dword(bytes, 8)?;
    let count = dword(bytes, 12)?;
    let symbols = part(bytes, offset, count * 18)?;
    let names = offset + symbols.len();
    let strings = part(bytes, names, dword(bytes, names)?)?;
    let mut entry = None;
    let mut imports = BTreeSet::new();
    let mut index = 0;
    while index < count {
        let sym = part(symbols, index * 18, 18)?;
        let raw = if dword(sym, 0)? == 0 {
            let start = dword(sym, 4)?;
            strings.get(start..).ok_or("COFF 字符串表越界")?
        } else {
            &sym[..8]
        };
        let name = raw.split(|b| *b == 0).next().unwrap();
        let section = word(sym, 12)?;
        if sym[16] == 2 {
            if matches!(name, b"main" | b"wmain") {
                if section == 0 || entry.is_some() {
                    return Err("COFF 入口无效或重复");
                }
                let header = part(sections, (section - 1) * 40, 40)?;
                if dword(header, 36)? & 0x20000000 == 0 || dword(sym, 8)? >= dword(header, 16)? {
                    return Err("COFF 入口未落在代码段内");
                }
                entry = Some(if name == b"main" { "main" } else { "wmain" });
            }
            if section == 0 && name.starts_with(b"lite_") {
                imports.insert(std::str::from_utf8(name).map_err(|_| "COFF 运行库符号无效")?);
            }
        }
        index += 1 + sym[17] as usize;
    }
    let entry = entry.ok_or("COFF 缺少入口")?;
    // A guaranteed trap can make the final report/collection unreachable.
    // Validate only *retained* dependencies here, including on cache hits.
    let tracing = imports.iter().any(|s| s.starts_with("lite_gc_"));
    let report = imports.contains("lite_report");
    if index != count
        || (tracing && !opts.gc)
        || (report && !opts.probe)
        || (imports.contains("lite_gc_probe") && !opts.probe)
    {
        return Err("COFF 符号表、GC 或探针与计划不符");
    }

    let mut relocs = 0;
    let mut line_tables = 0;
    for section in sections.as_chunks::<40>().0 {
        let size = dword(section, 16)?;
        let data = dword(section, 20)?;
        if data != 0 {
            let content = part(bytes, data, size)?;
            if section.starts_with(b".debug$S") {
                line_tables += lines(content)?;
            }
        }
        let start = dword(section, 24)?;
        let n = word(section, 32)?;
        let overflow = dword(section, 36)? & 0x01000000 != 0;
        let n = if overflow { dword(bytes, start)? } else { n };
        let entries = part(bytes, start, n * 10)?;
        for reloc in entries
            .as_chunks::<10>()
            .0
            .iter()
            .skip(usize::from(overflow))
        {
            if dword(reloc, 0)? >= size
                || dword(reloc, 4)? >= count
                || !(1..=16).contains(&word(reloc, 8)?)
            {
                return Err("COFF 重定位越界或类型无效");
            }
            relocs += 1;
        }
    }
    if !imports.is_empty() && relocs == 0 {
        return Err("COFF 缺少运行库重定位");
    }
    if opts.debug && line_tables == 0 {
        return Err("COFF 缺少 CodeView 行号");
    }
    Ok(
        json!({"machine":"AMD64","bytes":bytes.len(),"entry":entry,"symbols":count,
        "relocations":relocs,"line_tables":line_tables,"runtime_symbols":imports,
        "tracing":tracing,"report":report}),
    )
}

// MSF stream 1 starts with Version, Signature, Age, GUID. The directory
// can span non-contiguous pages even for small programs.
fn pdb_id(pdb: &[u8]) -> Check<(&[u8], usize)> {
    if !pdb.starts_with(b"Microsoft C/C++ MSF 7.00\r\n\x1aDS\0\0\0") {
        return Err("PDB MSF 签名错误");
    }
    let size = dword(pdb, 32)?;
    let len = dword(pdb, 44)?;
    if !matches!(size, 512 | 1024 | 2048 | 4096 | 8192 | 16384 | 32768)
        || size * dword(pdb, 40)? != pdb.len()
        || len > pdb.len()
    {
        return Err("PDB 页表无效");
    }
    let map = part(pdb, dword(pdb, 52)? * size, len.div_ceil(size) * 4)?;
    let mut directory = Vec::with_capacity(len);
    for page in map.as_chunks::<4>().0 {
        directory.extend_from_slice(part(pdb, dword(page, 0)? * size, size)?);
    }
    directory.truncate(len);
    let streams = dword(&directory, 0)?;
    let first = dword(&directory, 4)?;
    if streams < 2 || dword(&directory, 8)? < 28 {
        return Err("PDB 缺少信息流");
    }
    let skip = if first == u32::MAX as usize {
        0
    } else {
        first.div_ceil(size)
    };
    let info = dword(&directory, 4 + (streams + skip) * 4)? * size;
    Ok((part(pdb, info + 12, 16)?, dword(pdb, info + 8)?))
}

pub(super) fn image(bytes: &[u8], pdb: Option<&[u8]>) -> Check<Value> {
    let pe = dword(bytes, 60)?;
    if !bytes.starts_with(b"MZ")
        || part(bytes, pe, 4)? != b"PE\0\0"
        || word(bytes, pe + 4)? != 0x8664
        || word(bytes, pe + 22)? & 0x2002 != 2
    {
        return Err("需要 AMD64 PE 可执行文件");
    }
    let header = part(bytes, pe + 24, word(bytes, pe + 20)?)?;
    if word(header, 0)? != 0x20b || word(header, 68)? != 3 || dword(header, 72)? != 67108864 {
        return Err("PE32+ 子系统或栈配置错误");
    }
    let sections = part(bytes, pe + 24 + header.len(), word(bytes, pe + 6)? * 40)?;
    let entry = dword(header, 16)?;
    let debug = dword(header, 112 + 6 * 8)?;
    let mut text = 0;
    let mut valid = false;
    let mut id = None;
    for section in sections.as_chunks::<40>().0 {
        let rva = dword(section, 12)?;
        let data = part(bytes, dword(section, 20)?, dword(section, 16)?)?;
        let range = rva..rva + data.len();
        if dword(section, 36)? & 0x20000000 != 0 {
            valid |= range.contains(&entry);
            text += data.len();
        }
        if range.contains(&debug)
            && let Some(pdb) = pdb
        {
            let records = part(data, debug - rva, dword(header, 116 + 6 * 8)?)?;
            for item in records.as_chunks::<28>().0 {
                if dword(item, 12)? != 2 {
                    continue;
                }
                let record = part(bytes, dword(item, 24)?, dword(item, 16)?)?;
                let (guid, age) = pdb_id(pdb)?;
                if !record.starts_with(b"RSDS")
                    || part(record, 4, 16)? != guid
                    || dword(record, 20)? != age
                {
                    return Err("PE 与 PDB 的 GUID 或 age 不匹配");
                }
                id = Some(json!({"guid_le":guid,"age":age,"bytes":pdb.len()}));
            }
        }
    }
    if !valid || pdb.is_some() != id.is_some() {
        return Err("PE 入口或调试目录错误");
    }
    Ok(json!({"machine":"AMD64","bytes":bytes.len(),"code_bytes":text,"entry_rva":entry,"pdb":id}))
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Kv {
    Str(String),
    Num(i64),
    Table(Vec<(String, Kv)>),
}

impl Kv {
    pub(super) fn get(&self, key: &str) -> Option<&Kv> {
        match self {
            Kv::Table(items) => items
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(key))
                .map(|(_, v)| v),
            _ => None,
        }
    }

    pub(super) fn text(&self) -> Option<String> {
        match self {
            Kv::Str(s) => Some(s.clone()),
            Kv::Num(n) => Some(n.to_string()),
            Kv::Table(_) => None,
        }
    }
}

fn read_cstr(data: &[u8], pos: &mut usize) -> Option<String> {
    let end = data[*pos..].iter().position(|&b| b == 0)? + *pos;
    let s = String::from_utf8_lossy(&data[*pos..end]).into_owned();
    *pos = end + 1;
    Some(s)
}

fn take<const N: usize>(data: &[u8], pos: &mut usize) -> Option<[u8; N]> {
    let bytes: [u8; N] = data.get(*pos..*pos + N)?.try_into().ok()?;
    *pos += N;
    Some(bytes)
}

fn parse_table(data: &[u8], pos: &mut usize, depth: usize) -> Option<Vec<(String, Kv)>> {
    if depth > 32 {
        return None;
    }
    let mut items = Vec::new();
    while *pos < data.len() {
        let ty = data[*pos];
        *pos += 1;
        if ty == 0x08 || ty == 0x0B {
            return Some(items);
        }
        let name = read_cstr(data, pos)?;
        let value = match ty {
            0x00 => Kv::Table(parse_table(data, pos, depth + 1)?),
            0x01 => Kv::Str(read_cstr(data, pos)?),
            0x02 | 0x04 | 0x06 => Kv::Num(i32::from_le_bytes(take::<4>(data, pos)?) as i64),
            0x03 => Kv::Str(f32::from_le_bytes(take::<4>(data, pos)?).to_string()),
            0x07 => Kv::Num(u64::from_le_bytes(take::<8>(data, pos)?) as i64),
            0x0A => Kv::Num(i64::from_le_bytes(take::<8>(data, pos)?)),
            _ => return None,
        };
        items.push((name, value));
    }
    Some(items)
}

pub(super) fn parse_binary_kv(data: &[u8]) -> Option<Kv> {
    let mut pos = 0;
    parse_table(data, &mut pos, 0).map(Kv::Table)
}

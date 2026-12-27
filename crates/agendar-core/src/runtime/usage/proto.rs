#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wire<'a> {
    Varint(u64),
    Fixed64,
    Bytes(&'a [u8]),
    Fixed32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Malformed;

fn varint(buf: &[u8], at: &mut usize) -> Result<u64, Malformed> {
    let mut value = 0_u64;
    for shift in 0..10 {
        let byte = *buf.get(*at).ok_or(Malformed)?;
        *at += 1;
        if shift == 9 && byte > 1 {
            return Err(Malformed);
        }
        value |= u64::from(byte & 0x7f) << (7 * shift);
        if byte & 0x80 == 0 {
            return Ok(value);
        }
    }
    Err(Malformed)
}

pub fn fields(buf: &[u8]) -> Result<Vec<(u64, Wire<'_>)>, Malformed> {
    let mut at = 0;
    let mut out = Vec::new();
    while at < buf.len() {
        let tag = varint(buf, &mut at)?;
        let number = tag >> 3;
        if number == 0 {
            return Err(Malformed);
        }
        let value = match tag & 7 {
            0 => Wire::Varint(varint(buf, &mut at)?),
            1 => {
                at = at
                    .checked_add(8)
                    .filter(|end| *end <= buf.len())
                    .ok_or(Malformed)?;
                Wire::Fixed64
            }
            2 => {
                let len = usize::try_from(varint(buf, &mut at)?).map_err(|_| Malformed)?;
                let end = at
                    .checked_add(len)
                    .filter(|end| *end <= buf.len())
                    .ok_or(Malformed)?;
                let bytes = &buf[at..end];
                at = end;
                Wire::Bytes(bytes)
            }
            5 => {
                at = at
                    .checked_add(4)
                    .filter(|end| *end <= buf.len())
                    .ok_or(Malformed)?;
                Wire::Fixed32
            }
            _ => return Err(Malformed),
        };
        out.push((number, value));
    }
    Ok(out)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Generation {
    pub input: Option<u64>,
    pub total_output: Option<u64>,
    pub cache_read: Option<u64>,
    pub reasoning: Option<u64>,
    pub visible_output: Option<u64>,
    pub response_id: Option<String>,
    pub model: Option<String>,
    pub ts_ms: Option<i64>,
    pub step_uuid: Option<Vec<u8>>,
    pub has_usage: bool,
}

fn timestamp_ms(buf: &[u8]) -> Result<Option<i64>, Malformed> {
    let mut seconds = None;
    let mut nanos = 0_u64;
    for (number, value) in fields(buf)? {
        match (number, value) {
            (1, Wire::Varint(value)) => seconds = Some(value),
            (2, Wire::Varint(value)) => nanos = value,
            _ => {}
        }
    }
    Ok(seconds.filter(|seconds| *seconds > 0).and_then(|seconds| {
        let millis = i64::try_from(seconds).ok()?.checked_mul(1000)?;
        millis.checked_add(i64::try_from(nanos / 1_000_000).ok()?)
    }))
}

fn text(bytes: &[u8]) -> Option<String> {
    std::str::from_utf8(bytes).ok().map(str::to_owned)
}

pub fn generation(buf: &[u8]) -> Result<Generation, Malformed> {
    let mut out = Generation::default();
    for (number, value) in fields(buf)? {
        match (number, value) {
            (4, Wire::Bytes(uuid)) => out.step_uuid = Some(uuid.to_vec()),
            (1, Wire::Bytes(chat)) => {
                for (number, value) in fields(chat)? {
                    match (number, value) {
                        (4, Wire::Bytes(usage)) => {
                            out.has_usage = true;
                            for (number, value) in fields(usage)? {
                                match (number, value) {
                                    (2, Wire::Varint(v)) => out.input = Some(v),
                                    (3, Wire::Varint(v)) => out.total_output = Some(v),
                                    (5, Wire::Varint(v)) => out.cache_read = Some(v),
                                    (9, Wire::Varint(v)) => out.reasoning = Some(v),
                                    (10, Wire::Varint(v)) => out.visible_output = Some(v),
                                    (11, Wire::Bytes(id)) => out.response_id = text(id),
                                    _ => {}
                                }
                            }
                        }
                        (9, Wire::Bytes(meta)) => {
                            for (number, value) in fields(meta)? {
                                if let (4, Wire::Bytes(at)) = (number, value) {
                                    out.ts_ms = timestamp_ms(at)?;
                                }
                            }
                        }
                        (19, Wire::Bytes(model)) => out.model = text(model),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    Ok(out)
}

pub fn step(buf: &[u8]) -> Result<(Option<Vec<u8>>, Option<i64>), Malformed> {
    let mut uuid = None;
    let mut ts = None;
    for (number, value) in fields(buf)? {
        match (number, value) {
            (1, Wire::Bytes(at)) => ts = timestamp_ms(at)?,
            (12, Wire::Bytes(id)) => uuid = Some(id.to_vec()),
            _ => {}
        }
    }
    Ok((uuid, ts))
}

#[doc(hidden)]
pub mod encode {
    pub fn varint(mut value: u64, out: &mut Vec<u8>) {
        loop {
            let byte = (value & 0x7f) as u8;
            value >>= 7;
            if value == 0 {
                out.push(byte);
                return;
            }
            out.push(byte | 0x80);
        }
    }

    pub fn uint(number: u64, value: u64, out: &mut Vec<u8>) {
        varint(number << 3, out);
        varint(value, out);
    }

    pub fn bytes(number: u64, value: &[u8], out: &mut Vec<u8>) {
        varint((number << 3) | 2, out);
        varint(value.len() as u64, out);
        out.extend_from_slice(value);
    }

    pub fn timestamp(ms: i64) -> Vec<u8> {
        let mut out = Vec::new();
        uint(1, u64::try_from(ms / 1000).unwrap_or(0), &mut out);
        uint(
            2,
            u64::try_from((ms % 1000) * 1_000_000).unwrap_or(0),
            &mut out,
        );
        out
    }
}

#[cfg(test)]
mod tests {
    use super::encode::{bytes, timestamp, uint};
    use super::*;

    #[test]
    fn a_generation_and_a_step_decode_and_text_is_skipped() {
        let mut usage = Vec::new();
        uint(2, 512, &mut usage);
        uint(3, 90, &mut usage);
        uint(5, 15_820, &mut usage);
        uint(9, 30, &mut usage);
        uint(10, 60, &mut usage);
        bytes(11, b"resp-1", &mut usage);
        let mut chat = Vec::new();
        bytes(4, &usage, &mut chat);
        bytes(19, b"gemini-4-neon", &mut chat);
        bytes(20, b"secret conversation text", &mut chat);
        let mut root = Vec::new();
        bytes(1, &chat, &mut root);
        bytes(4, b"uuid-1", &mut root);
        let generation = generation(&root).expect("decodes");
        assert_eq!(generation.input, Some(512));
        assert_eq!(generation.total_output, Some(90));
        assert_eq!(generation.reasoning, Some(30));
        assert_eq!(generation.response_id.as_deref(), Some("resp-1"));
        assert_eq!(generation.model.as_deref(), Some("gemini-4-neon"));
        assert_eq!(generation.step_uuid.as_deref(), Some(&b"uuid-1"[..]));
        assert_eq!(generation.ts_ms, None);

        let mut meta = Vec::new();
        bytes(1, &timestamp(1_764_230_400_123), &mut meta);
        bytes(12, b"uuid-1", &mut meta);
        assert_eq!(
            step(&meta).expect("step"),
            (Some(b"uuid-1".to_vec()), Some(1_764_230_400_123))
        );
    }

    #[test]
    fn malformed_wire_is_refused() {
        assert_eq!(fields(&[0x0a, 0x05, 1, 2]), Err(Malformed));
        assert_eq!(fields(&[0x08]), Err(Malformed));
        assert_eq!(fields(&[0x0b]), Err(Malformed));
        assert_eq!(fields(&[0x00, 0x01]), Err(Malformed));
        let eleven = [
            0x08, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01,
        ];
        assert_eq!(fields(&eleven), Err(Malformed));
        let max = [
            0x08, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01,
        ];
        assert_eq!(fields(&max), Ok(vec![(1, Wire::Varint(u64::MAX))]));
    }
}

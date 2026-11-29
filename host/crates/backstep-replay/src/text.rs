//! Recordings sent as text over a serial port: the firmware writes each
//! as `BSREC BEGIN <bytes>`, lines of hex digits, and `BSREC END <crc>`
//! (the CRC-32 of the file's bytes), optionally after `BSREC RUN <n>`
//! when it sends several, or `BSREC NONE ...` for a run it could not
//! record. [`import`] turns a captured console log back into files.

use backstep_core::crc32::crc32;

/// One recording found in a capture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Imported {
    /// The `BSREC RUN` number before it, if any.
    pub run: Option<u32>,
    /// The recording's bytes, or why it could not be rebuilt (damaged,
    /// cut short, or not recorded at all).
    pub data: Result<Vec<u8>, String>,
}

/// Every recording in `text`, in order. Lines may have any surrounding
/// whitespace (`\r\n` included); other lines are ignored.
#[must_use]
pub fn import(text: &str) -> Vec<Imported> {
    let mut out = Vec::new();
    let mut run = None;
    let mut block: Option<(usize, String)> = None;
    for line in text.lines().map(str::trim) {
        if let Some(rest) = line.strip_prefix("BSREC RUN ") {
            if block.take().is_some() {
                out.push(Imported {
                    run,
                    data: Err("cut short (no BSREC END)".into()),
                });
            }
            run = rest.trim().parse().ok();
        } else if line.starts_with("BSREC NONE") {
            out.push(Imported {
                run: run.take(),
                data: Err(format!("not recorded: {line}")),
            });
        } else if let Some(rest) = line.strip_prefix("BSREC BEGIN ") {
            if block.is_some() {
                out.push(Imported {
                    run,
                    data: Err("cut short (no BSREC END)".into()),
                });
            }
            block = Some((rest.trim().parse().unwrap_or(usize::MAX), String::new()));
        } else if let Some(rest) = line.strip_prefix("BSREC END ") {
            if let Some((size, hex)) = block.take() {
                out.push(Imported {
                    run: run.take(),
                    data: decode(size, &hex, rest.trim()),
                });
            }
        } else if let Some((_, hex)) = block.as_mut() {
            hex.push_str(line);
        }
    }
    if block.is_some() {
        out.push(Imported {
            run,
            data: Err("cut short (no BSREC END)".into()),
        });
    }
    out
}

fn decode(size: usize, hex: &str, crc: &str) -> Result<Vec<u8>, String> {
    let crc = u32::from_str_radix(crc.trim_start_matches("0x").trim_start_matches("0X"), 16)
        .map_err(|_| format!("bad CRC {crc:?}"))?;
    if hex.len() % 2 != 0 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("the hex lines are damaged".into());
    }
    let data: Vec<u8> = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap_or(0))
        .collect();
    if data.len() != size {
        return Err(format!("{} bytes received, {size} sent", data.len()));
    }
    if crc32(&data) != crc {
        return Err("CRC-32 mismatch: the transfer is damaged".into());
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(data: &[u8]) -> String {
        const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
        let hex: String = data
            .iter()
            .flat_map(|b| [DIGITS[usize::from(b >> 4)], DIGITS[usize::from(b & 15)]])
            .map(char::from)
            .collect();
        let lines: Vec<&str> = hex
            .as_bytes()
            .chunks(64)
            .map(|c| std::str::from_utf8(c).unwrap())
            .collect();
        format!(
            "BSREC BEGIN {}\r\n{}\r\nBSREC END 0x{:08X}\r\n",
            data.len(),
            lines.join("\r\n"),
            crc32(data)
        )
    }

    #[test]
    fn rebuilds_numbered_and_unnumbered_recordings() {
        let a: Vec<u8> = (0..100u8).collect();
        let b = vec![7u8; 33];
        let text = format!(
            "banner\nBSREC RUN 1\nnoise\n{}BSREC RUN 2\nBSREC NONE loads 9 dropped 3\nBSREC RUN 3\n{}{}",
            block(&a),
            block(&b),
            block(&a)
        );
        let got = import(&text);
        assert_eq!(got.len(), 4);
        assert_eq!(
            got[0],
            Imported {
                run: Some(1),
                data: Ok(a.clone())
            }
        );
        assert_eq!(got[1].run, Some(2));
        assert!(got[1].data.as_ref().unwrap_err().contains("not recorded"));
        assert_eq!(
            got[2],
            Imported {
                run: Some(3),
                data: Ok(b)
            }
        );
        assert_eq!(
            got[3],
            Imported {
                run: None,
                data: Ok(a)
            }
        );
    }

    #[test]
    fn damage_is_reported() {
        let a: Vec<u8> = (0..80u8).collect();
        let good = block(&a);
        let flipped = good.replacen("0001", "0101", 1);
        assert!(import(&flipped)[0]
            .data
            .as_ref()
            .unwrap_err()
            .contains("CRC"));
        let short = good.replacen("BEGIN 80", "BEGIN 81", 1);
        assert!(import(&short)[0]
            .data
            .as_ref()
            .unwrap_err()
            .contains("81 sent"));
        let cut = good.replace("BSREC END", "xx");
        assert!(import(&cut)[0]
            .data
            .as_ref()
            .unwrap_err()
            .contains("cut short"));
        let junk = good.replacen("00", "0G", 1);
        assert!(import(&junk)[0]
            .data
            .as_ref()
            .unwrap_err()
            .contains("damaged"));
        assert_eq!(import("nothing here").len(), 0);
    }
}

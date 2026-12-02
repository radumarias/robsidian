//! `yrs-check <key-hex> <aad> <dump-file>`: prints a JSON line with the replayed text.

use p0_s4_yrs_check::replay;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let [_, key_hex, aad, path] = args.as_slice() else {
        eprintln!("usage: yrs-check <key-hex> <aad> <dump-file>");
        std::process::exit(2);
    };
    let key: Vec<u8> = (0..key_hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&key_hex[i..i + 2], 16).expect("hex key"))
        .collect();
    let dump = std::fs::read(path).expect("read dump");
    match replay(&key, aad.as_bytes(), &dump) {
        Ok(r) => {
            let hex: String = r.full_update.iter().map(|b| format!("{b:02x}")).collect();
            println!(
                "{{\"text\":{:?},\"updates\":{},\"plaintextBytes\":{},\"fullUpdateHex\":\"{}\"}}",
                r.text, r.updates, r.plaintext_bytes, hex
            );
        }
        Err(e) => {
            eprintln!("replay failed: {e}");
            std::process::exit(1);
        }
    }
}

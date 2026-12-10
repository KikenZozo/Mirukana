//! Licence tool for the maintainer (simulated "purchase": there is no payment backend yet).
//!
//! ```text
//! licensectl keygen  <dir>                         # writes secret.key and public.key (base64)
//! licensectl issue   <secret.key> <plan> [days] [machine-hash ...]
//!                                                  # plan: monthly | lifetime ; prints a key
//! licensectl verify  <public.key> <token> [machine-hash]
//! licensectl machine <install-id>                  # prints the hash to put in a licence
//! ```

use std::time::{SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use licensing::{evaluate, issue, machine_hash, KeyPair, LicensePayload, LicenseStatus, Plan};

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn read_key(path: &str) -> [u8; 32] {
    let raw = std::fs::read_to_string(path).unwrap_or_else(|e| die(&format!("cannot read {path}: {e}")));
    let bytes = STANDARD.decode(raw.trim()).unwrap_or_else(|_| die("key file is not base64"));
    bytes.try_into().unwrap_or_else(|_| die("key must be 32 bytes"))
}

fn die(msg: &str) -> ! {
    eprintln!("error: {msg}");
    std::process::exit(2)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("keygen") => {
            let dir = args.get(1).map(String::as_str).unwrap_or(".");
            std::fs::create_dir_all(dir).unwrap_or_else(|e| die(&e.to_string()));
            let kp = KeyPair::generate();
            std::fs::write(format!("{dir}/secret.key"), STANDARD.encode(kp.secret_bytes())).unwrap_or_else(|e| die(&e.to_string()));
            std::fs::write(format!("{dir}/public.key"), STANDARD.encode(kp.public_bytes())).unwrap_or_else(|e| die(&e.to_string()));
            println!("wrote {dir}/secret.key (KEEP PRIVATE) and {dir}/public.key (embed in the app)");
        }
        Some("issue") => {
            let (Some(secret), Some(plan)) = (args.get(1), args.get(2)) else { die("usage: issue <secret.key> <monthly|lifetime> [days] [machine-hash...]") };
            let kp = KeyPair::from_secret_bytes(read_key(secret));
            let plan = match plan.as_str() {
                "monthly" => Plan::SupporterMonthly,
                "lifetime" => Plan::SupporterLifetime,
                _ => die("plan must be monthly or lifetime"),
            };
            let days: i64 = args.get(3).and_then(|d| d.parse().ok()).unwrap_or(31);
            let machines: Vec<String> = args.iter().skip(4).cloned().collect();
            let payload = LicensePayload {
                v: 1,
                license_id: format!("L-{:x}", now()),
                plan,
                issued_at: now(),
                expires_at: (plan == Plan::SupporterMonthly).then(|| now() + days * 86_400),
                machine_ids: machines,
            };
            println!("{}", issue(&kp, &payload));
        }
        Some("verify") => {
            let (Some(public), Some(token)) = (args.get(1), args.get(2)) else { die("usage: verify <public.key> <token> [machine-hash]") };
            let status = evaluate(&read_key(public), Some(token), now(), args.get(3).map(String::as_str));
            match status {
                LicenseStatus::Active(l) => println!("ACTIVE  plan={:?} expires_at={:?}", l.plan, l.expires_at),
                LicenseStatus::Expired(l) => println!("EXPIRED plan={:?} expires_at={:?}", l.plan, l.expires_at),
                LicenseStatus::Invalid(e) => println!("INVALID {e}"),
                LicenseStatus::None => println!("NONE"),
            }
        }
        Some("machine") => println!("{}", machine_hash(args.get(1).map(String::as_str).unwrap_or(""))),
        _ => die("commands: keygen | issue | verify | machine (see the file header)"),
    }
}

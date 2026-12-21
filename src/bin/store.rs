use mini_lsm::Db;
use std::io::{self, BufRead, Write};
use std::time::Instant;

fn main() -> io::Result<()> {
    let mut args = std::env::args().skip(1);
    let path = args.next().expect("store DIRECTORY [flush threshold]");
    let mut db = Db::open(path, args.next().map(|s| s.parse().unwrap()).unwrap_or(256))?;
    let mut stdout = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let line = line?;
        let mut parts = line.splitn(3, ' ');
        let op = parts.next().unwrap();
        let key = parts.next().unwrap_or("");
        let start = Instant::now();
        let mut value = None;
        match op {
            "PUT" => db.write(key.into(), Some(parts.next().unwrap_or("").into()))?,
            "DEL" => db.write(key.into(), None)?,
            "GET" => value = db.get(key)?,
            "FLUSH" => db.flush()?,
            "RESET" => db.stats = Default::default(),
            "STATS" => {
                let s = db.stats;
                writeln!(
                    stdout,
                    "{} {} {} {} {}",
                    s.written, s.logical, s.gets, s.reads, s.cache_hits
                )?;
                stdout.flush()?;
                continue;
            }
            _ => return Err(io::Error::other("unknown command")),
        }
        writeln!(
            stdout,
            "{} {}",
            start.elapsed().as_nanos(),
            serde_json::to_string(&value)?
        )?;
        stdout.flush()?;
    }
    Ok(())
}

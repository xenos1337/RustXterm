//! Remote host monitoring (the MobaXterm status bar below SSH sessions).

use std::time::Instant;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MonitorStats {
    pub hostname: String,
    pub cpu_percent: Option<f32>,
    pub mem_used: u64,
    pub mem_total: u64,
    pub net_rx_rate: Option<f64>,
    pub net_tx_rate: Option<f64>,
    pub uptime_secs: Option<u64>,
    pub users: Option<u32>,
    pub disk_percent: Option<u32>,
    pub load: String,
}

/// POSIX shell loop that prints one block of statistics every 2 seconds.
/// It exits on its own as soon as the channel is closed (echo fails).
pub const SCRIPT: &str = "sh -c \"while :; do echo @@HOST; hostname 2>/dev/null || uname -n; \
echo @@CPU; head -n1 /proc/stat 2>/dev/null; \
echo @@MEM; grep -E '^(MemTotal|MemAvailable):' /proc/meminfo 2>/dev/null; \
echo @@NET; cat /proc/net/dev 2>/dev/null; \
echo @@UP; cat /proc/uptime 2>/dev/null; \
echo @@LOAD; cat /proc/loadavg 2>/dev/null; \
echo @@USR; who 2>/dev/null | wc -l; \
echo @@DF; df -P / 2>/dev/null | tail -n 1; \
echo @@END || exit 0; sleep 2; done\"";

#[derive(Default)]
pub struct MonitorParser {
    buffer: String,
    prev_cpu: Option<(u64, u64)>,
    prev_net: Option<(u64, u64, Instant)>,
}

impl MonitorParser {
    /// Feed raw output; returns the stats of the last complete block, if any.
    pub fn feed(&mut self, data: &[u8], now: Instant) -> Option<MonitorStats> {
        self.buffer.push_str(&String::from_utf8_lossy(data));
        let mut latest = None;
        while let Some(idx) = self.buffer.find("@@END") {
            let block: String = self.buffer[..idx].to_owned();
            let rest_start = self.buffer[idx..]
                .find('\n')
                .map(|n| idx + n + 1)
                .unwrap_or(self.buffer.len());
            self.buffer.drain(..rest_start);
            latest = Some(self.parse_block(&block, now));
        }
        if self.buffer.len() > 1 << 20 {
            self.buffer.clear();
        }
        latest
    }

    pub fn parse_block(&mut self, block: &str, now: Instant) -> MonitorStats {
        let mut stats = MonitorStats::default();
        let mut section = "";
        let mut mem_available = None;
        let mut net_rx = 0u64;
        let mut net_tx = 0u64;
        let mut net_seen = false;
        for raw in block.lines() {
            let line = raw.trim();
            if let Some(name) = line.strip_prefix("@@") {
                section = match name {
                    "HOST" => "HOST",
                    "CPU" => "CPU",
                    "MEM" => "MEM",
                    "NET" => "NET",
                    "UP" => "UP",
                    "LOAD" => "LOAD",
                    "USR" => "USR",
                    "DF" => "DF",
                    _ => "",
                };
                continue;
            }
            if line.is_empty() {
                continue;
            }
            match section {
                "HOST" => {
                    if stats.hostname.is_empty() {
                        stats.hostname = line.to_owned();
                    }
                }
                "CPU" => {
                    let nums: Vec<u64> = line
                        .split_whitespace()
                        .skip(1)
                        .filter_map(|v| v.parse().ok())
                        .collect();
                    if nums.len() >= 4 {
                        let total = nums.iter().take(8).fold(0u64, |acc, v| acc.saturating_add(*v));
                        let idle = nums[3].saturating_add(nums.get(4).copied().unwrap_or(0));
                        if let Some((pt, pi)) = self.prev_cpu {
                            let dt = total.saturating_sub(pt);
                            let di = idle.saturating_sub(pi);
                            if dt > 0 {
                                stats.cpu_percent =
                                    Some((100.0 * (1.0 - di as f32 / dt as f32)).clamp(0.0, 100.0));
                            }
                        }
                        self.prev_cpu = Some((total, idle));
                    }
                }
                "MEM" => {
                    let mut parts = line.split_whitespace();
                    let key = parts.next().unwrap_or("");
                    let kb: u64 = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                    match key {
                        "MemTotal:" => stats.mem_total = kb.saturating_mul(1024),
                        "MemAvailable:" => mem_available = Some(kb.saturating_mul(1024)),
                        _ => {}
                    }
                }
                "NET" => {
                    if let Some((iface, rest)) = line.split_once(':') {
                        let iface = iface.trim();
                        if iface == "lo" || iface.contains('|') {
                            continue;
                        }
                        let fields: Vec<u64> = rest
                            .split_whitespace()
                            .filter_map(|v| v.parse().ok())
                            .collect();
                        if fields.len() >= 9 {
                            net_rx = net_rx.saturating_add(fields[0]);
                            net_tx = net_tx.saturating_add(fields[8]);
                            net_seen = true;
                        }
                    }
                }
                "UP" => {
                    stats.uptime_secs = line
                        .split_whitespace()
                        .next()
                        .and_then(|v| v.parse::<f64>().ok())
                        .map(|v| v as u64);
                }
                "LOAD" => {
                    stats.load = line.split_whitespace().take(3).collect::<Vec<_>>().join(" ");
                }
                "USR" => stats.users = line.parse().ok(),
                "DF" => {
                    stats.disk_percent = line
                        .split_whitespace()
                        .find(|f| f.ends_with('%'))
                        .and_then(|f| f.trim_end_matches('%').parse().ok());
                }
                _ => {}
            }
        }
        if let Some(avail) = mem_available {
            stats.mem_used = stats.mem_total.saturating_sub(avail);
        }
        if net_seen {
            if let Some((prx, ptx, pt)) = self.prev_net {
                let dt = now.duration_since(pt).as_secs_f64();
                if dt > 0.0 {
                    stats.net_rx_rate = Some(net_rx.saturating_sub(prx) as f64 / dt);
                    stats.net_tx_rate = Some(net_tx.saturating_sub(ptx) as f64 / dt);
                }
            }
            self.prev_net = Some((net_rx, net_tx, now));
        }
        stats
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn block(cpu: &str, rx: u64, tx: u64) -> String {
        format!(
            "@@HOST\nweb01\n@@CPU\n{cpu}\n@@MEM\nMemTotal:       8000000 kB\nMemAvailable:   6000000 kB\n\
@@NET\nInter-|   Receive                                                |  Transmit\n face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed\n    lo: 999 1 0 0 0 0 0 0 999 1 0 0 0 0 0 0\n  eth0: {rx} 10 0 0 0 0 0 0 {tx} 10 0 0 0 0 0 0\n\
@@UP\n93784.55 180000.00\n@@LOAD\n0.15 0.10 0.05 1/123 4567\n@@USR\n2\n@@DF\n/dev/sda1 100 64 36 64% /\n@@END\n"
        )
    }

    #[test]
    fn parses_blocks_and_rates() {
        let mut p = MonitorParser::default();
        let t0 = Instant::now();
        let first = p
            .feed(block("cpu  100 0 100 800 0 0 0 0 0 0", 1000, 2000).as_bytes(), t0)
            .unwrap();
        assert_eq!(first.hostname, "web01");
        assert_eq!(first.cpu_percent, None);
        assert_eq!(first.mem_total, 8_000_000 * 1024);
        assert_eq!(first.mem_used, 2_000_000 * 1024);
        assert_eq!(first.uptime_secs, Some(93784));
        assert_eq!(first.users, Some(2));
        assert_eq!(first.disk_percent, Some(64));
        assert_eq!(first.load, "0.15 0.10 0.05");
        assert_eq!(first.net_rx_rate, None);

        // Second block split across two reads.
        let b = block("cpu  150 0 150 900 0 0 0 0 0 0", 3000, 2500);
        let (a, c) = b.split_at(40);
        assert!(p.feed(a.as_bytes(), t0 + Duration::from_secs(2)).is_none());
        let second = p.feed(c.as_bytes(), t0 + Duration::from_secs(2)).unwrap();
        // total delta 200, idle delta 100 -> 50% busy
        assert!((second.cpu_percent.unwrap() - 50.0).abs() < 0.01);
        assert!((second.net_rx_rate.unwrap() - 1000.0).abs() < 0.01);
        assert!((second.net_tx_rate.unwrap() - 250.0).abs() < 0.01);
    }

    #[test]
    fn huge_numbers_do_not_overflow() {
        let max = u64::MAX;
        let cpu = format!("cpu  {max} {max} {max} {max} {max} {max} {max} {max} {max} {max}");
        let text = format!(
            "@@CPU\n{cpu}\n@@MEM\nMemTotal: {max} kB\nMemAvailable: {max} kB\n\
@@NET\n  eth0: {max} 1 0 0 0 0 0 0 {max} 1 0 0 0 0 0 0\n  eth1: {max} 1 0 0 0 0 0 0 {max} 1 0 0 0 0 0 0\n\
@@UP\n1e300 0\n@@USR\n99999999999999999999\n@@DF\n/dev/sda1 1 1 1 99999999999% /\n@@END\n"
        );
        let mut p = MonitorParser::default();
        let t0 = Instant::now();
        let first = p.feed(text.as_bytes(), t0).unwrap();
        assert_eq!(first.mem_total, max);
        assert_eq!(first.mem_used, 0);
        assert_eq!(first.uptime_secs, Some(max));
        assert_eq!(first.users, None);
        assert_eq!(first.disk_percent, None);
        let second = p.feed(text.as_bytes(), t0 + Duration::from_secs(2)).unwrap();
        assert_eq!(second.cpu_percent, None);
        assert_eq!(second.net_rx_rate, Some(0.0));
        assert_eq!(second.net_tx_rate, Some(0.0));
    }
}

use crate::models::{UsageSnapshot, ProviderId, ProviderHealth, ProviderUsageGroup};
use crate::provider::Provider;
use async_trait::async_trait;
use std::time::Duration;
use chrono::Utc;
use serde::Deserialize;

/// 探測到的候選程序。欄位沿用舊 PowerShell 腳本輸出的 JSON 形狀（ports 是數字陣列），
/// 讓 `snapshot()` 後段的 `extract_csrf`／`extract_ports`／`post_rpc` 流程不用改。
#[derive(Debug)]
struct DiscoveredProcess {
    _process_id: u32,
    command_line: Option<String>,
    ports: Option<serde_json::Value>,
}

/// 候選程序判斷：只認命令列含 `--csrf_token`（IDE 的 language server）或 `language_server.exe`。
/// 刻意排除無 `--csrf_token` 的 `agy.exe`：agy 1.5+ 的本機埠強制驗未公開的 CSRF token（必回 401），
/// 且 `agy.exe` 是前台 TUI，探測其內部埠若發生協定不匹配會把 Go `TLS handshake error` 直接印到使用者終端機畫面；
/// 純 `agy` CLI 情境統一交給下方的唯讀 `agy -p "/quota"` 退路。
fn is_antigravity_candidate(name: &str, command_line: &str) -> bool {
    name.eq_ignore_ascii_case("language_server.exe")
        || command_line.to_ascii_lowercase().contains("--csrf_token")
}

/// 依 PID 把監聽表配給候選程序。同一個連接埠常在 IPv4 與 IPv6 各監聽一次，去重後只打一次 RPC。
fn pair_ports(candidates: Vec<(u32, String)>, listeners: &[(u32, u16)]) -> Vec<DiscoveredProcess> {
    candidates
        .into_iter()
        .map(|(pid, command_line)| {
            let mut ports: Vec<u16> = listeners
                .iter()
                .filter(|(owner, _)| *owner == pid)
                .map(|(_, port)| *port)
                .collect();
            ports.sort_unstable();
            ports.dedup();
            DiscoveredProcess {
                _process_id: pid,
                command_line: Some(command_line),
                ports: Some(serde_json::Value::from(ports)),
            }
        })
        .collect()
}

/// MIB TCP 表的 `dwLocalPort` 只有低 16 位有效，而且是網路位元組序（big-endian）。
fn port_from_network_order(raw: u32) -> u16 {
    u16::from_be((raw & 0xFFFF) as u16)
}

/// 同步探測：sysinfo 列程序找候選，有找到才用 GetExtendedTcpTable 查監聽連接埠。
/// 取代原本每輪 spawn powershell.exe（PowerShell 卡死時 QuotaGem 會跟著卡、還會一直堆程序）。
#[cfg(windows)]
fn discover_processes() -> anyhow::Result<Vec<DiscoveredProcess>> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always),
    );

    let own_pid = std::process::id();
    let candidates: Vec<(u32, String)> = sys
        .processes()
        .values()
        .filter(|p| p.pid().as_u32() != own_pid)
        .filter_map(|p| {
            let command_line = p
                .cmd()
                .iter()
                .map(|arg| arg.to_string_lossy())
                .collect::<Vec<_>>()
                .join(" ");
            is_antigravity_candidate(&p.name().to_string_lossy(), &command_line)
                .then(|| (p.pid().as_u32(), command_line))
        })
        .collect();

    // 沒找到候選程序就不查連接埠，跟舊腳本一樣。
    if candidates.is_empty() {
        return Ok(Vec::new());
    }

    Ok(pair_ports(candidates, &tcp_listeners()?))
}

#[cfg(not(windows))]
fn discover_processes() -> anyhow::Result<Vec<DiscoveredProcess>> {
    Err(anyhow::anyhow!("Antigravity discovery is only supported on Windows"))
}

/// 列出 IPv4 與 IPv6 所有 LISTEN 狀態的 (PID, 本機連接埠)。
/// 單一位址族失敗只記 log，另一個照用；兩個都失敗才回錯。
#[cfg(windows)]
fn tcp_listeners() -> anyhow::Result<Vec<(u32, u16)>> {
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        MIB_TCP6ROW_OWNER_PID, MIB_TCP6TABLE_OWNER_PID, MIB_TCPROW_OWNER_PID, MIB_TCPTABLE_OWNER_PID,
    };
    use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6};

    let ipv4 = read_tcp_table(AF_INET).map(|buf| {
        // SAFETY: buf 由 read_tcp_table 以 AF_INET 填入，版面就是 MIB_TCPTABLE_OWNER_PID。
        unsafe {
            table_rows::<MIB_TCPROW_OWNER_PID>(
                &buf,
                std::mem::offset_of!(MIB_TCPTABLE_OWNER_PID, table),
            )
        }
        .iter()
        .map(|row| (row.dwOwningPid, port_from_network_order(row.dwLocalPort)))
        .collect::<Vec<_>>()
    });
    let ipv6 = read_tcp_table(AF_INET6).map(|buf| {
        // SAFETY: buf 由 read_tcp_table 以 AF_INET6 填入，版面就是 MIB_TCP6TABLE_OWNER_PID。
        unsafe {
            table_rows::<MIB_TCP6ROW_OWNER_PID>(
                &buf,
                std::mem::offset_of!(MIB_TCP6TABLE_OWNER_PID, table),
            )
        }
        .iter()
        .map(|row| (row.dwOwningPid, port_from_network_order(row.dwLocalPort)))
        .collect::<Vec<_>>()
    });

    match (ipv4, ipv6) {
        (Err(v4), Err(v6)) => Err(anyhow::anyhow!("TCP listener tables unavailable: IPv4: {:#}; IPv6: {:#}", v4, v6)),
        (v4, v6) => {
            let mut listeners = Vec::new();
            for (family, result) in [("IPv4", v4), ("IPv6", v6)] {
                match result {
                    Ok(rows) => listeners.extend(rows),
                    Err(e) => log::warn!("Antigravity {} listener table unavailable: {:#}", family, e),
                }
            }
            Ok(listeners)
        }
    }
}

/// 呼叫 GetExtendedTcpTable（TCP_TABLE_OWNER_PID_LISTENER）取回整張表的原始緩衝區。
/// 先問大小再配置；兩次呼叫之間表變大會再回 ERROR_INSUFFICIENT_BUFFER，重試幾次即可。
/// 用 `Vec<u64>` 當底層確保對齊（表內欄位最大是 u32）。
#[cfg(windows)]
fn read_tcp_table(family: u16) -> anyhow::Result<Vec<u64>> {
    use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, FALSE, NO_ERROR};
    use windows_sys::Win32::NetworkManagement::IpHelper::{GetExtendedTcpTable, TCP_TABLE_OWNER_PID_LISTENER};

    let mut buf: Vec<u64> = Vec::new();
    let mut size: u32 = 0;
    for _ in 0..4 {
        let ptr = if buf.is_empty() { std::ptr::null_mut() } else { buf.as_mut_ptr().cast() };
        // SAFETY: ptr 為 null（只問大小）或指向至少 size 位元組的緩衝區。
        let ret = unsafe {
            GetExtendedTcpTable(ptr, &mut size, FALSE, u32::from(family), TCP_TABLE_OWNER_PID_LISTENER, 0)
        };
        match ret {
            NO_ERROR => return Ok(buf),
            ERROR_INSUFFICIENT_BUFFER => buf = vec![0u64; (size as usize).div_ceil(8)],
            code => return Err(anyhow::anyhow!("GetExtendedTcpTable(af={}) failed with code {}", family, code)),
        }
    }
    Err(anyhow::anyhow!("GetExtendedTcpTable(af={}) kept growing between calls", family))
}

/// 把 MIB_TCP*TABLE_OWNER_PID 緩衝區切成 row slice。筆數以緩衝區實際容量為上限，避免越界。
///
/// # Safety
/// `buf` 必須是 GetExtendedTcpTable 填好、版面為「u32 筆數 + 從 `rows_offset` 起的 `Row` 陣列」的表。
#[cfg(windows)]
unsafe fn table_rows<Row>(buf: &[u64], rows_offset: usize) -> &[Row] {
    let bytes = std::mem::size_of_val(buf);
    if bytes < rows_offset {
        return &[];
    }
    let base = buf.as_ptr().cast::<u8>();
    let declared = base.cast::<u32>().read() as usize;
    let capacity = (bytes - rows_offset) / std::mem::size_of::<Row>();
    std::slice::from_raw_parts(base.add(rows_offset).cast::<Row>(), declared.min(capacity))
}

/// 欄位名同時認兩種來源：language server RPC 用駝峰（`remainingFraction`），
/// `agy -p "/quota" --output-format json` 用底線（`remaining_fraction`）。
#[derive(Deserialize, Debug)]
struct AntigravityQuotaBucket {
    window: Option<String>,
    #[serde(rename = "remainingFraction", alias = "remaining_fraction")]
    remaining_fraction: Option<f64>,
    #[serde(rename = "resetTime", alias = "reset_time")]
    reset_time: Option<serde_json::Value>,
}

#[derive(Deserialize, Debug)]
struct AntigravityQuotaGroup {
    #[serde(rename = "displayName", alias = "name")]
    display_name: Option<String>,
    buckets: Option<Vec<AntigravityQuotaBucket>>,
}

#[derive(Deserialize, Debug)]
struct AntigravityQuotaSummary {
    response: Option<AntigravityQuotaSummaryResponse>,
}

#[derive(Deserialize, Debug)]
struct AntigravityQuotaSummaryResponse {
    groups: Option<Vec<AntigravityQuotaGroup>>,
}

/// 單次 RPC 呼叫的三態結果，用來區分「協定正確但被 HTTP 層拒絕」與「連線／TLS 握手失敗」。
enum RpcOutcome {
    /// 收到 2xx 且成功解析 JSON。
    Success(serde_json::Value),
    /// 已完成 HTTP(S) 通訊並收到非 2xx（如 401）或非 JSON 回應；
    /// 代表該連接埠的傳輸協定已吻合，不可再降級改用明文 `http` 重撞同一個 HTTPS 埠。
    HttpRejected,
    /// 連線或 TLS 握手失敗（例如拿 `https` 連到明文 HTTP 埠），可改試下一個 scheme。
    TransportError,
}

/// 探測順序永遠先 `https` 再 `http`：
/// - 對 Go HTTPS 埠送明文 `http` 會觸發伺服器端印出 `http: TLS handshake error ... client sent an HTTP request to an HTTPS server`；
/// - 反之對 Go 明文 HTTP 埠送 TLS ClientHello 只會靜默回 400、不印 stderr 錯誤，且客戶端拿到 `TransportError` 後仍可退回 `http`。
const RPC_SCHEMES: &[&str] = &["https", "http"];

pub struct AntigravityProvider {
    client: reqwest::Client,
}

impl AntigravityProvider {
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .danger_accept_invalid_certs(true) // 接受 127.0.0.1 自簽憑證
            .timeout(Duration::from_millis(2500))
            .build()
            .unwrap_or_default();
        Self { client }
    }

    async fn post_rpc(&self, port: u16, scheme: &str, csrf: &str, method: &str) -> RpcOutcome {
        let url = format!(
            "{}://127.0.0.1:{}/exa.language_server_pb.LanguageServerService/{}",
            scheme, port, method
        );
        let mut req = self.client.post(&url)
            .header("Content-Type", "application/json")
            .header("Connect-Protocol-Version", "1");
        // IDE 的 language_server.exe 會用 --csrf_token 開 server 並要求此 header；
        // csrf 為空時省略。
        if !csrf.is_empty() {
            req = req.header("X-Codeium-Csrf-Token", csrf);
        }
        let res = req
            .body("{}")
            .send()
            .await;

        match res {
            Ok(response) => {
                if response.status().is_success() {
                    match response.json::<serde_json::Value>().await {
                        Ok(json) => RpcOutcome::Success(json),
                        Err(_) => RpcOutcome::HttpRejected,
                    }
                } else {
                    RpcOutcome::HttpRejected
                }
            }
            Err(_) => RpcOutcome::TransportError,
        }
    }

    async fn probe_port(&self, port: u16, csrf: &str) -> Option<UsageSnapshot> {
        for scheme in RPC_SCHEMES {
            let status = match self.post_rpc(port, scheme, csrf, "GetUserStatus").await {
                RpcOutcome::Success(val) => val,
                RpcOutcome::HttpRejected => break,
                RpcOutcome::TransportError => continue,
            };

            if !is_logged_in(&status) {
                break;
            }

            if let RpcOutcome::Success(sum_val) =
                self.post_rpc(port, scheme, csrf, "RetrieveUserQuotaSummary").await
            {
                let last_updated = Utc::now().to_rfc3339();
                if let Some(snap) = extract_antigravity_quota(sum_val, last_updated) {
                    return Some(snap);
                }
            }
            break;
        }
        None
    }
}

fn extract_csrf(cmd_line: &str) -> Option<String> {
    let token_flag = "--csrf_token";
    if let Some(idx) = cmd_line.find(token_flag) {
        let sub = &cmd_line[idx + token_flag.len()..];
        let mut parts = sub.split_whitespace();
        parts.next().map(|s| s.to_string())
    } else {
        None
    }
}

fn extract_ports(ports_val: &serde_json::Value) -> Vec<u16> {
    match ports_val {
        serde_json::Value::Number(num) => {
            if let Some(port) = num.as_u64() {
                vec![port as u16]
            } else {
                vec![]
            }
        }
        serde_json::Value::Array(arr) => {
            arr.iter()
                .filter_map(|val| {
                    match val {
                        serde_json::Value::Number(num) => num.as_u64().map(|p| p as u16),
                        serde_json::Value::String(s) => s.parse::<u16>().ok(),
                        _ => None,
                    }
                })
                .collect()
        }
        serde_json::Value::String(s) => {
            if let Ok(port) = s.parse::<u16>() {
                vec![port]
            } else {
                vec![]
            }
        }
        _ => vec![],
    }
}

fn is_logged_in(status: &serde_json::Value) -> bool {
    status.pointer("/userStatus/planStatus").is_some()
}

fn used_percent_from_fraction(fraction: f64) -> Option<f64> {
    if fraction < 0.0 || fraction > 1.0 {
        None
    } else {
        Some((1.0 - fraction) * 100.0)
    }
}

fn find_bucket(buckets: &[AntigravityQuotaBucket], target_window: &str) -> Option<AntigravityQuotaBucket> {
    buckets.iter()
        .find(|b| {
            b.window.as_ref()
                .map(|w| w.trim().to_lowercase() == target_window)
                .unwrap_or(false)
        })
        .map(|b| AntigravityQuotaBucket {
            window: b.window.clone(),
            remaining_fraction: b.remaining_fraction,
            reset_time: b.reset_time.clone(),
        })
}

fn pick_tightest(groups: &[ProviderUsageGroup], is_session: bool) -> Option<(f64, Option<serde_json::Value>)> {
    let mut best: Option<(f64, Option<serde_json::Value>)> = None;
    for g in groups {
        let percent = if is_session { g.session_percent } else { g.weekly_percent };
        let reset_at = if is_session { &g.session_reset_at } else { &g.weekly_reset_at };
        if let Some(p) = percent {
            if best.is_none() || p > best.as_ref().unwrap().0 {
                best = Some((p, reset_at.clone()));
            }
        }
    }
    best
}

/// 還沒開始計時的額度窗口，重置時間會給 Unix 紀元 `1970-01-01T00:00:00Z`（實測「Claude and GPT
/// models」整組沒用過時就是這樣）。照原樣傳下去，前端倒數會算成過去時間，所以紀元以前一律當沒有。
fn normalize_reset_time(value: Option<serde_json::Value>) -> Option<serde_json::Value> {
    let value = value?;
    if let Some(text) = value.as_str() {
        if let Ok(parsed) = chrono::DateTime::parse_from_rfc3339(text) {
            if parsed.timestamp() <= 0 {
                return None;
            }
        }
    }
    Some(value)
}

/// 找到窗口卻沒有 remainingFraction 時當 0（額度用完）：兩種來源都會省略零值欄位，
/// 用完的那一格就只剩 window 和 resetTime。沒有這個窗口才是真的沒資料。
fn used_percent_of(bucket: Option<&AntigravityQuotaBucket>) -> Option<f64> {
    bucket.and_then(|b| used_percent_from_fraction(b.remaining_fraction.unwrap_or(0.0)))
}

fn extract_antigravity_quota(summary: serde_json::Value, last_updated: String) -> Option<UsageSnapshot> {
    let summary_struct: AntigravityQuotaSummary = serde_json::from_value(summary).ok()?;
    let groups = summary_struct.response?.groups?;
    snapshot_from_groups(groups, last_updated)
}

fn snapshot_from_groups(groups: Vec<AntigravityQuotaGroup>, last_updated: String) -> Option<UsageSnapshot> {
    let mut parsed_groups = Vec::new();
    for group in groups {
        let label = match group.display_name {
            Some(label) => label,
            None => continue,
        };
        let buckets = group.buckets.unwrap_or_default();

        let five_hour = find_bucket(&buckets, "5h");
        let weekly = find_bucket(&buckets, "weekly");

        let session_percent = used_percent_of(five_hour.as_ref());
        let weekly_percent = used_percent_of(weekly.as_ref());

        if session_percent.is_none() && weekly_percent.is_none() {
            continue;
        }

        parsed_groups.push(ProviderUsageGroup {
            label,
            session_percent,
            session_reset_at: if session_percent.is_some() {
                normalize_reset_time(five_hour.and_then(|b| b.reset_time))
            } else {
                None
            },
            weekly_percent,
            weekly_reset_at: if weekly_percent.is_some() {
                normalize_reset_time(weekly.and_then(|b| b.reset_time))
            } else {
                None
            },
        });
    }

    if parsed_groups.is_empty() {
        return None;
    }

    let top_session = pick_tightest(&parsed_groups, true);
    let top_weekly = pick_tightest(&parsed_groups, false);

    Some(UsageSnapshot {
        provider: ProviderId::Antigravity,
        display_name: "Antigravity".to_string(),
        session_percent: top_session.as_ref().map(|t| t.0).unwrap_or(0.0),
        session_reset_at: top_session.and_then(|t| t.1),
        weekly_percent: top_weekly.as_ref().map(|t| t.0).unwrap_or(0.0),
        weekly_reset_at: top_weekly.and_then(|t| t.1),
        last_updated,
        health: Some(ProviderHealth::Available),
        groups: Some(parsed_groups),
    })
}

// ── agy CLI 退路 ────────────────────────────────────────────────────────────
// agy 1.5.x 起自帶的 loopback server 也要求 X-Codeium-Csrf-Token，而 token 不在命令列上，
// 上面的 RPC 探測對純 agy CLI 只會拿到 401。官方給的唯讀出口是 print mode 的 `/quota`：
// `agy -p "/quota" --output-format json` 約 3 秒，回傳跟 RPC 同一份分組額度，
// 不用 agy 開著，只要裝了、登入過。

/// agy 從 1.1.11 起，`-p "/quota"` 在本機直接回答，不開 agent 對話、不花額度、不留對話紀錄。
/// 更舊的版本會把 "/quota" 當成一般提問丟給模型，每輪都燒額度，所以先擋版本。
const MIN_AGY_PRINT_QUOTA_VERSION: (u64, u64, u64) = (1, 1, 11);
/// 平常 `--version` 0.3 秒、`/quota` 3 秒，但 agy 自動更新後第一次啟動（新的 240MB 執行檔）
/// 實測 `--version` 超過 5 秒（2026-11-30，agy 1.5.20）。逾時會被節流記成失敗、30 分鐘不重試，
/// 所以上限放寬到冷啟動也夠；正常情況不會等到。
const AGY_VERSION_TIMEOUT: Duration = Duration::from_secs(20);
const AGY_QUOTA_TIMEOUT: Duration = Duration::from_secs(30);

/// CLI 退路的開關。None＝還沒確認版本；Some(true)＝可用；Some(false)＝版本太舊，
/// 或回了不像唯讀指令的結果。關掉後這次執行期間不再叫，寧可顯示「無法取得」，
/// 也不要每 5 分鐘替使用者開一輪對話燒額度。
static AGY_CLI_ALLOWED: std::sync::Mutex<Option<bool>> = std::sync::Mutex::new(None);

fn agy_cli_allowed() -> Option<bool> {
    *AGY_CLI_ALLOWED.lock().unwrap_or_else(|e| e.into_inner())
}

fn set_agy_cli_allowed(allowed: bool) {
    *AGY_CLI_ALLOWED.lock().unwrap_or_else(|e| e.into_inner()) = Some(allowed);
}

/// 兩次 `agy -p "/quota"` 之間至少隔多久。agy 每跑一次就把 `~/.gemini/config/mcp_config.json`
/// 裡的 MCP 伺服器全部啟動一遍（2026-11-29 實測 agy 1.5.20：一次 45 個子孫程序，標了 disabled 的也照開，
/// `--settings` 沒有能關掉 MCP 的鍵），跟著 5 分鐘刷新走等於每 5 分鐘爆一次程序。
/// 額度窗口是 5 小時與每週，30 分鐘的新鮮度夠用；成功與失敗都記，免得 agy 登出或逾時時照樣每輪重撞。
const AGY_CLI_MIN_INTERVAL: Duration = Duration::from_secs(30 * 60);

enum AgyCliOutcome {
    Ok(UsageSnapshot),
    Failed(String),
}

struct AgyCliCache {
    at: std::time::Instant,
    outcome: AgyCliOutcome,
}

/// 用 tokio 的鎖、而且跨過整個 CLI 呼叫都拿著：啟動時兩個面板同時初次載入，
/// 第二個會等第一個跑完直接拿快取，不會同時叫兩次 agy。
static AGY_CLI_CACHE: tokio::sync::Mutex<Option<AgyCliCache>> = tokio::sync::Mutex::const_new(None);

/// 使用者按了「重新整理用量」：下一次 CLI 退路不看節流，直接重抓。
static AGY_CLI_FORCE_NEXT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn request_fresh_agy_quota() {
    AGY_CLI_FORCE_NEXT.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// 上次 CLI 結果還能不能沿用。純函式，時間由呼叫端給，方便測試。
fn should_reuse_agy_cli(last_at: Option<std::time::Instant>, now: std::time::Instant, force: bool) -> bool {
    !force && last_at.is_some_and(|at| now.saturating_duration_since(at) < AGY_CLI_MIN_INTERVAL)
}

/// 有節流的 CLI 退路。沿用的快照保留原本的 `last_updated`，面板看得到資料實際多舊。
async fn snapshot_from_agy_cli_throttled() -> anyhow::Result<UsageSnapshot> {
    let mut cache = AGY_CLI_CACHE.lock().await;
    let force = AGY_CLI_FORCE_NEXT.swap(false, std::sync::atomic::Ordering::SeqCst);
    let now = std::time::Instant::now();
    if should_reuse_agy_cli(cache.as_ref().map(|c| c.at), now, force) {
        if let Some(c) = cache.as_ref() {
            return match &c.outcome {
                AgyCliOutcome::Ok(snap) => Ok(snap.clone()),
                AgyCliOutcome::Failed(msg) => Err(anyhow::anyhow!("{} (agy CLI 30 分鐘內不重試)", msg)),
            };
        }
    }

    let result = snapshot_from_agy_cli().await;
    *cache = Some(AgyCliCache {
        at: now,
        outcome: match &result {
            Ok(snap) => AgyCliOutcome::Ok(snap.clone()),
            Err(e) => AgyCliOutcome::Failed(format!("{:#}", e)),
        },
    });
    result
}

/// 定位 agy 執行檔。開機自啟或從檔案總管開的 GUI 程式，PATH 不一定有 agy，
/// 所以先找官方安裝位置 `%LOCALAPPDATA%\agy\bin\agy.exe`，再掃 PATH。
fn find_agy_command() -> Option<std::path::PathBuf> {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let candidate = std::path::Path::new(&local).join("agy").join("bin").join("agy.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join("agy.exe"))
        .find(|candidate| candidate.is_file())
}

/// 從 `agy --version` 的輸出（例如 `1.5.18`）取出版本號。
fn parse_agy_version(text: &str) -> Option<(u64, u64, u64)> {
    text.split_whitespace().find_map(|token| {
        let token = token.trim_start_matches(['v', 'V']);
        let mut parts = token.split('.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next()?.parse().ok()?;
        let patch: String = parts.next()?.chars().take_while(|c| c.is_ascii_digit()).collect();
        Some((major, minor, patch.parse().ok()?))
    })
}

fn agy_command(agy: &std::path::Path) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new(agy);
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true); // 逾時丟掉 future 時一併收掉 agy，不會越堆越多
    #[cfg(windows)]
    {
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    cmd
}

/// 第一次用 CLI 退路前確認版本；確認過就記住結果。叫不動 `--version` 時不記，下輪再試。
async fn ensure_agy_cli_supported(agy: &std::path::Path) -> anyhow::Result<()> {
    match agy_cli_allowed() {
        Some(true) => return Ok(()),
        Some(false) => return Err(anyhow::anyhow!("agy CLI quota fallback disabled for this session")),
        None => {}
    }

    let output = tokio::time::timeout(AGY_VERSION_TIMEOUT, agy_command(agy).arg("--version").output())
        .await
        .map_err(|_| anyhow::anyhow!("agy --version timed out"))??;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let version = parse_agy_version(&stdout)
        .ok_or_else(|| anyhow::anyhow!("cannot parse agy version from {:?}", stdout.trim()))?;

    let supported = version >= MIN_AGY_PRINT_QUOTA_VERSION;
    set_agy_cli_allowed(supported);
    if supported {
        Ok(())
    } else {
        Err(anyhow::anyhow!("agy {}.{}.{} is older than 1.1.11 and has no read-only /quota", version.0, version.1, version.2))
    }
}

#[derive(Deserialize, Debug)]
struct AgyPrintResult {
    status: Option<String>,
    num_turns: Option<u64>,
    command: Option<AgyPrintCommand>,
}

#[derive(Deserialize, Debug)]
struct AgyPrintCommand {
    name: Option<String>,
    data: Option<AgyUsageData>,
}

#[derive(Deserialize, Debug)]
struct AgyUsageData {
    groups: Option<Vec<AntigravityQuotaGroup>>,
}

#[derive(Debug)]
enum AgyQuotaError {
    /// agy 把 "/quota" 當成一般提問跑了 agent 對話。退路要整個關掉，免得每輪燒額度。
    RanAgentTurn,
    Other(anyhow::Error),
}

/// 解析 `agy -p "/quota" --output-format json` 的輸出。stdout 正常只有一行 JSON；
/// 萬一前面混了別的字，退一步找最後一行 JSON。
fn parse_agy_quota_output(stdout: &str, last_updated: String) -> Result<UsageSnapshot, AgyQuotaError> {
    let trimmed = stdout.trim();
    let result: AgyPrintResult = serde_json::from_str(trimmed)
        .or_else(|first_err| {
            trimmed
                .lines()
                .rev()
                .find(|line| line.trim_start().starts_with('{'))
                .ok_or(first_err)
                .and_then(serde_json::from_str)
        })
        .map_err(|e| AgyQuotaError::Other(anyhow::anyhow!("agy quota output is not JSON: {}", e)))?;

    let is_read_only_answer = result.num_turns == Some(0)
        && result.command.as_ref().and_then(|c| c.name.as_deref()) == Some("usage");
    if !is_read_only_answer {
        return Err(if result.num_turns.unwrap_or(0) > 0 {
            AgyQuotaError::RanAgentTurn
        } else {
            AgyQuotaError::Other(anyhow::anyhow!("agy quota answered without usage data (status {:?})", result.status))
        });
    }

    if result.status.as_deref() != Some("SUCCESS") {
        return Err(AgyQuotaError::Other(anyhow::anyhow!("agy quota status {:?}", result.status)));
    }

    let groups = result
        .command
        .and_then(|c| c.data)
        .and_then(|d| d.groups)
        .ok_or_else(|| AgyQuotaError::Other(anyhow::anyhow!("agy quota has no groups")))?;
    snapshot_from_groups(groups, last_updated)
        .ok_or_else(|| AgyQuotaError::Other(anyhow::anyhow!("agy quota groups have no 5h or weekly window")))
}

async fn snapshot_from_agy_cli() -> anyhow::Result<UsageSnapshot> {
    let agy = find_agy_command().ok_or_else(|| anyhow::anyhow!("agy CLI not installed"))?;
    ensure_agy_cli_supported(&agy).await?;

    let output = tokio::time::timeout(
        AGY_QUOTA_TIMEOUT,
        agy_command(&agy)
            // --log-file NUL：每次 print mode 預設會在 ~/.gemini/antigravity-cli/log 多開一個 log 檔
            .args(["-p", "/quota", "--output-format", "json", "--log-file", "NUL"])
            .output(),
    )
    .await
    .map_err(|_| anyhow::anyhow!("agy -p /quota timed out"))??;

    let stdout = String::from_utf8_lossy(&output.stdout);
    match parse_agy_quota_output(&stdout, Utc::now().to_rfc3339()) {
        Ok(snapshot) => Ok(snapshot),
        Err(AgyQuotaError::RanAgentTurn) => {
            set_agy_cli_allowed(false);
            Err(anyhow::anyhow!("agy treated /quota as a prompt; CLI quota fallback disabled"))
        }
        Err(AgyQuotaError::Other(e)) => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            Err(e.context(format!("agy exit {:?}, stderr: {}", output.status.code(), stderr.trim())))
        }
    }
}

#[async_trait]
impl Provider for AntigravityProvider {
    async fn snapshot(&self) -> anyhow::Result<UsageSnapshot> {
        // 列程序與讀 TCP 表都是同步系統呼叫，丟到 blocking 執行緒，不卡 async runtime。
        let processes = tokio::task::spawn_blocking(discover_processes)
            .await
            .map_err(|e| anyhow::anyhow!("Antigravity discovery task failed: {}", e))??;

        for proc in processes {
            let cmd_line = match proc.command_line {
                Some(ref c) if !c.is_empty() => c,
                _ => continue,
            };

            // IDE 端從命令列的 --csrf_token 取得。沒有 token 的候選（只剩 language_server.exe）csrf 留空照試，
            // 被 401 拒絕就交給下方的 CLI 退路；純 agy CLI 已在候選階段排除。
            let csrf = extract_csrf(cmd_line).unwrap_or_default();

            let ports_val = match proc.ports {
                Some(ref val) => val,
                None => continue,
            };

            let ports = extract_ports(ports_val);

            for port in ports {
                if let Some(snap) = self.probe_port(port, &csrf).await {
                    return Ok(snap);
                }
            }
        }

        // IDE 沒開、或只有要 CSRF 的 agy CLI 在跑：改問 agy 的唯讀 /quota（有 30 分鐘節流）。
        snapshot_from_agy_cli_throttled()
            .await
            .map_err(|e| e.context("No logged-in Antigravity language server found; agy CLI fallback failed"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agy_cli_throttle_reuses_within_interval_only() {
        let t0 = std::time::Instant::now();
        // 沒抓過：一定要叫
        assert!(!should_reuse_agy_cli(None, t0, false));
        // 剛抓過：沿用
        assert!(should_reuse_agy_cli(Some(t0), t0 + Duration::from_secs(60), false));
        assert!(should_reuse_agy_cli(Some(t0), t0 + AGY_CLI_MIN_INTERVAL - Duration::from_secs(1), false));
        // 滿 30 分鐘：重抓
        assert!(!should_reuse_agy_cli(Some(t0), t0 + AGY_CLI_MIN_INTERVAL, false));
        // 使用者按重新整理：不管多新都重抓
        assert!(!should_reuse_agy_cli(Some(t0), t0 + Duration::from_secs(1), true));
        // 時鐘倒退（不該發生）時 saturating 成 0，視為剛抓過
        assert!(should_reuse_agy_cli(Some(t0 + Duration::from_secs(5)), t0, false));
    }

    #[tokio::test]
    async fn test_antigravity_provider_live() {
        let provider = AntigravityProvider::new();
        match provider.snapshot().await {
            Ok(snap) => {
                println!("Live Antigravity usage retrieved successfully:");
                println!("Display Name: {}", snap.display_name);
                println!("Session: {}% (reset: {:?})", snap.session_percent, snap.session_reset_at);
                println!("Weekly: {}% (reset: {:?})", snap.weekly_percent, snap.weekly_reset_at);
                if let Some(groups) = snap.groups {
                    for g in groups {
                        println!("  Group: {}", g.label);
                        println!("    Session: {:?}%", g.session_percent);
                        println!("    Weekly: {:?}%", g.weekly_percent);
                    }
                }
            }
            Err(e) => {
                println!("Failed to retrieve live Antigravity snapshot: {}", e);
            }
        }
    }

    #[test]
    fn candidate_matches_csrf_token_in_command_line() {
        let ide_cmd = r"C:\Users\me\AppData\Local\Programs\Antigravity\resources\app\extensions\antigravity\bin\language_server_windows_x64.exe --enable_lsp --csrf_token 1f2e3d4c-aaaa-bbbb-cccc-0123456789ab --extension_server_port 52100";
        assert!(is_antigravity_candidate("language_server_windows_x64.exe", ide_cmd));
        // PowerShell 的 -match 不分大小寫
        assert!(is_antigravity_candidate("whatever.exe", "foo --CSRF_TOKEN abc"));
    }

    #[test]
    fn candidate_matches_language_server_and_skips_bare_agy_tui() {
        assert!(is_antigravity_candidate("language_server.exe", "language_server.exe --port 1234"));
        assert!(is_antigravity_candidate("Language_Server.exe", ""));
        // 無 --csrf_token 的 agy.exe 走 CLI `/quota` 退路，不進埠探測以免污染前台 TUI stderr
        assert!(!is_antigravity_candidate("agy.exe", r"C:\tools\agy.exe"));
        assert!(!is_antigravity_candidate("AGY.EXE", ""));
        // 若未來命令列帶 --csrf_token 仍可命中
        assert!(is_antigravity_candidate("agy.exe", "agy.exe --csrf_token tok"));
    }

    #[tokio::test]
    async fn probe_port_starts_with_tls_client_hello_not_plain_http() {
        use std::io::Read;

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        let accept_first_byte = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut first = [0u8; 1];
            stream.read_exact(&mut first).unwrap();
            first[0]
        });

        let provider = AntigravityProvider::new();
        let _ = provider.probe_port(port, "test-csrf").await;

        let first_byte = accept_first_byte.join().unwrap();
        // 0x16 = TLS Handshake record；若是明文 HTTP POST 第一個 byte 會是 b'P' (0x50)
        assert_eq!(
            first_byte, 0x16,
            "expected TLS ClientHello (0x16) first to avoid Go HTTPS server TLS handshake error spam, got 0x{:02x}",
            first_byte
        );
    }

    #[test]
    fn candidate_rejects_unrelated_processes() {
        assert!(!is_antigravity_candidate("Code.exe", r"C:\VSCode\Code.exe --type=renderer"));
        assert!(!is_antigravity_candidate("agy.exe.bak", ""));
        assert!(!is_antigravity_candidate("language_server_windows_x64.exe", "language_server_windows_x64.exe --enable_lsp"));
        assert!(!is_antigravity_candidate("myagy.exe", "--csrf"));
    }

    #[test]
    fn pair_ports_assigns_listeners_by_pid() {
        let candidates = vec![
            (100, "agy.exe".to_string()),
            (200, "language_server.exe --csrf_token t".to_string()),
            (300, "agy.exe --no-server".to_string()),
        ];
        let listeners = [(100, 52100), (999, 8080), (200, 42001), (200, 42000), (4, 445)];

        let paired = pair_ports(candidates, &listeners);
        assert_eq!(paired.len(), 3);

        assert_eq!(paired[0]._process_id, 100);
        assert_eq!(paired[0].command_line.as_deref(), Some("agy.exe"));
        assert_eq!(extract_ports(paired[0].ports.as_ref().unwrap()), vec![52100]);

        assert_eq!(paired[1]._process_id, 200);
        assert_eq!(extract_ports(paired[1].ports.as_ref().unwrap()), vec![42000, 42001]);

        // 沒有監聽的程序仍保留（ports 為空陣列），交給下游跳過
        assert_eq!(paired[2]._process_id, 300);
        assert!(extract_ports(paired[2].ports.as_ref().unwrap()).is_empty());
    }

    #[test]
    fn pair_ports_dedups_same_port_on_ipv4_and_ipv6() {
        let paired = pair_ports(vec![(7, "agy.exe".to_string())], &[(7, 52100), (7, 52100), (7, 52101)]);
        assert_eq!(extract_ports(paired[0].ports.as_ref().unwrap()), vec![52100, 52101]);
    }

    #[test]
    fn port_from_network_order_reads_low_16_bits_big_endian() {
        assert_eq!(port_from_network_order(u32::from(52100u16.to_be())), 52100);
        assert_eq!(port_from_network_order(u32::from(443u16.to_be())), 443);
        // 高 16 位是垃圾也不影響
        assert_eq!(port_from_network_order(0xDEAD_0000 | u32::from(8080u16.to_be())), 8080);
    }

    /// 真機探測：開一個監聽 socket，確認 GetExtendedTcpTable 讀得到本程序的 PID 與連接埠（IPv4、IPv6 各一）。
    #[cfg(windows)]
    #[test]
    fn tcp_listeners_reports_own_listening_ports() {
        let v4 = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let v4_port = v4.local_addr().unwrap().port();
        let v6 = std::net::TcpListener::bind("[::1]:0").ok();
        let pid = std::process::id();

        let listeners = tcp_listeners().unwrap();
        assert!(listeners.contains(&(pid, v4_port)), "IPv4 port {} not found for pid {}", v4_port, pid);
        if let Some(v6) = v6 {
            let v6_port = v6.local_addr().unwrap().port();
            assert!(listeners.contains(&(pid, v6_port)), "IPv6 port {} not found for pid {}", v6_port, pid);
        }
    }

    #[test]
    fn test_antigravity_quota_parsing_fixture() {
        let fixture_str = r#"{
          "response": {
            "groups": [
              {
                "displayName": "Gemini Models",
                "buckets": [
                  {
                    "window": "weekly",
                    "remainingFraction": 0.96395016,
                    "resetTime": "2026-06-22T06:32:23Z"
                  },
                  {
                    "window": "5h",
                    "remainingFraction": 0.9967988,
                    "resetTime": "2026-06-19T15:57:12Z"
                  }
                ]
              },
              {
                "displayName": "Claude and GPT models",
                "buckets": [
                  {
                    "window": "weekly",
                    "remainingFraction": 1,
                    "resetTime": "2026-06-26T11:42:55Z"
                  },
                  {
                    "window": "5h",
                    "remainingFraction": 1,
                    "resetTime": "2026-06-19T16:42:55Z"
                  }
                ]
              }
            ]
          }
        }"#;

        let summary: serde_json::Value = serde_json::from_str(fixture_str).unwrap();
        let snap = extract_antigravity_quota(summary, "2026-06-19T20:00:00Z".to_string()).unwrap();

        assert_eq!(snap.provider, ProviderId::Antigravity);
        assert_eq!(snap.display_name, "Antigravity");
        assert_eq!(snap.health, Some(ProviderHealth::Available));
        assert_eq!(snap.last_updated, "2026-06-19T20:00:00Z");

        let groups = snap.groups.unwrap();
        assert_eq!(groups.len(), 2);

        let gemini = groups.iter().find(|g| g.label == "Gemini Models").unwrap();
        assert!((gemini.session_percent.unwrap() - 0.32012).abs() < 1e-4);
        assert_eq!(gemini.session_reset_at.as_ref().unwrap().as_str().unwrap(), "2026-06-19T15:57:12Z");
        assert!((gemini.weekly_percent.unwrap() - 3.604984).abs() < 1e-4);
        assert_eq!(gemini.weekly_reset_at.as_ref().unwrap().as_str().unwrap(), "2026-06-22T06:32:23Z");

        let claude_gpt = groups.iter().find(|g| g.label == "Claude and GPT models").unwrap();
        assert_eq!(claude_gpt.session_percent.unwrap(), 0.0);
        assert_eq!(claude_gpt.weekly_percent.unwrap(), 0.0);

        assert!((snap.session_percent - 0.32012).abs() < 1e-4);
        assert_eq!(snap.session_reset_at.as_ref().unwrap().as_str().unwrap(), "2026-06-19T15:57:12Z");
        assert!((snap.weekly_percent - 3.604984).abs() < 1e-4);
        assert_eq!(snap.weekly_reset_at.as_ref().unwrap().as_str().unwrap(), "2026-06-22T06:32:23Z");
    }

    /// 2026-11-27 agy 1.5.18 實機輸出（`agy -p "/quota" --output-format json`），description 欄位縮短。
    const AGY_QUOTA_FIXTURE: &str = r#"{"conversation_id":"","status":"SUCCESS","response":"Gemini Models\tWeekly Limit Remaining\t98%\t2026-12-04T11:20:55Z\n","duration_seconds":0,"num_turns":0,"usage":{"input_tokens":0,"output_tokens":0,"thinking_tokens":0,"cache_read_tokens":0,"total_tokens":0},"command":{"name":"usage","data":{"description":"Within each group, models share a weekly limit and a 5-hour limit.","groups":[{"name":"Gemini Models","description":"Models within this group: Gemini 4 Neon","buckets":[{"id":"gemini-weekly","name":"Weekly Limit Remaining","description":"You have used some of your weekly limit.","window":"weekly","remaining_fraction":0.9814301133155823,"reset_time":"2026-12-04T11:20:55Z"},{"id":"gemini-5h","name":"Five Hour Limit Remaining","description":"You have used some of your 5-hour limit.","window":"5h","remaining_fraction":0.9782804250717163,"reset_time":"2026-11-27T16:20:55Z"}]},{"name":"Claude and GPT models","description":"Models within this group: Claude Opus 5.5","buckets":[{"id":"3p-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":1,"reset_time":"1970-01-01T00:00:00Z"},{"id":"3p-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":1,"reset_time":"1970-01-01T00:00:00Z"}]}]}}}"#;

    #[test]
    fn agy_cli_quota_output_maps_groups_and_windows() {
        let snap = parse_agy_quota_output(AGY_QUOTA_FIXTURE, "2026-11-27T12:20:00Z".to_string()).unwrap();
        assert_eq!(snap.provider, ProviderId::Antigravity);
        assert_eq!(snap.health, Some(ProviderHealth::Available));

        let groups = snap.groups.unwrap();
        assert_eq!(groups.len(), 2);

        let gemini = groups.iter().find(|g| g.label == "Gemini Models").unwrap();
        assert!((gemini.session_percent.unwrap() - 2.171957).abs() < 1e-4);
        assert_eq!(gemini.session_reset_at.as_ref().unwrap().as_str().unwrap(), "2026-11-27T16:20:55Z");
        assert!((gemini.weekly_percent.unwrap() - 1.856989).abs() < 1e-4);
        assert_eq!(gemini.weekly_reset_at.as_ref().unwrap().as_str().unwrap(), "2026-12-04T11:20:55Z");

        // 沒用過的那組：已用 0%，重置時間是紀元 1970，要變成「沒有」，不能讓前端倒數到過去
        let claude_gpt = groups.iter().find(|g| g.label == "Claude and GPT models").unwrap();
        assert_eq!(claude_gpt.session_percent, Some(0.0));
        assert_eq!(claude_gpt.weekly_percent, Some(0.0));
        assert!(claude_gpt.session_reset_at.is_none());
        assert!(claude_gpt.weekly_reset_at.is_none());

        // 整體取最緊的那組
        assert!((snap.session_percent - 2.171957).abs() < 1e-4);
        assert_eq!(snap.session_reset_at.as_ref().unwrap().as_str().unwrap(), "2026-11-27T16:20:55Z");
    }

    #[test]
    fn agy_cli_quota_output_survives_leading_noise() {
        let noisy = format!("warning: something\n{}\n", AGY_QUOTA_FIXTURE);
        assert!(parse_agy_quota_output(&noisy, "t".to_string()).is_ok());
    }

    #[test]
    fn agy_cli_quota_output_detects_agent_turn() {
        // 2026-11-27 實測：prompt 不是剛好 "/quota" 時，agy 開了一輪對話（num_turns 1、沒有 command）
        let ran_turn = r#"{"conversation_id":"00000000","status":"SUCCESS","response":"","num_turns":1,"usage":{"total_tokens":14976}}"#;
        assert!(matches!(parse_agy_quota_output(ran_turn, "t".to_string()), Err(AgyQuotaError::RanAgentTurn)));
    }

    #[test]
    fn agy_cli_quota_output_rejects_other_commands_and_errors() {
        let other_command = r#"{"status":"SUCCESS","num_turns":0,"command":{"name":"credits","data":{}}}"#;
        assert!(matches!(parse_agy_quota_output(other_command, "t".to_string()), Err(AgyQuotaError::Other(_))));

        let failed = r#"{"status":"ERROR","num_turns":0,"command":{"name":"usage"}}"#;
        assert!(matches!(parse_agy_quota_output(failed, "t".to_string()), Err(AgyQuotaError::Other(_))));

        assert!(matches!(parse_agy_quota_output("", "t".to_string()), Err(AgyQuotaError::Other(_))));
    }

    #[test]
    fn exhausted_window_without_fraction_counts_as_fully_used() {
        // 零值欄位會被省略：用完的那格只剩 window 和 reset_time
        let groups: Vec<AntigravityQuotaGroup> = serde_json::from_str(
            r#"[{"name":"Gemini Models","buckets":[
                {"window":"5h","reset_time":"2026-11-27T16:20:55Z"},
                {"window":"weekly","remaining_fraction":0.4,"reset_time":"2026-12-04T11:20:55Z"}
            ]}]"#,
        )
        .unwrap();
        let snap = snapshot_from_groups(groups, "t".to_string()).unwrap();
        let gemini = &snap.groups.unwrap()[0];
        assert_eq!(gemini.session_percent, Some(100.0));
        assert_eq!(gemini.session_reset_at.as_ref().unwrap().as_str().unwrap(), "2026-11-27T16:20:55Z");
        assert!((gemini.weekly_percent.unwrap() - 60.0).abs() < 1e-9);
    }

    #[test]
    fn group_without_any_window_is_skipped() {
        let groups: Vec<AntigravityQuotaGroup> =
            serde_json::from_str(r#"[{"name":"Empty","buckets":[{"window":"daily","remaining_fraction":0.5}]}]"#).unwrap();
        assert!(snapshot_from_groups(groups, "t".to_string()).is_none());
    }

    #[test]
    fn agy_version_parsing_and_gate() {
        assert_eq!(parse_agy_version("1.5.18\n"), Some((1, 5, 18)));
        assert_eq!(parse_agy_version("agy v1.1.11-beta"), Some((1, 1, 11)));
        assert_eq!(parse_agy_version("garbage"), None);
        assert!((1, 5, 18) >= MIN_AGY_PRINT_QUOTA_VERSION);
        assert!((1, 1, 11) >= MIN_AGY_PRINT_QUOTA_VERSION);
        assert!((1, 1, 10) < MIN_AGY_PRINT_QUOTA_VERSION);
        assert!((1, 0, 99) < MIN_AGY_PRINT_QUOTA_VERSION);
    }

    /// 真機：跑一次 agy CLI 退路。沒裝 agy 的機器直接略過；有裝就必須拿到額度。
    #[tokio::test]
    async fn agy_cli_fallback_live() {
        if find_agy_command().is_none() {
            println!("agy not installed, skipped");
            return;
        }
        let snap = snapshot_from_agy_cli().await.expect("agy CLI fallback should return quota");
        let groups = snap.groups.unwrap();
        println!("agy CLI groups: {}", groups.len());
        for g in &groups {
            println!("  {}: 5h {:?}% reset {:?} | weekly {:?}% reset {:?}", g.label, g.session_percent, g.session_reset_at, g.weekly_percent, g.weekly_reset_at);
        }
        assert!(!groups.is_empty());
    }
}

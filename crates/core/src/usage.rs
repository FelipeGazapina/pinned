//! Token use read from Claude Code's transcripts, priced with LiteLLM's public price list, as T3
//! Code's Usage page does.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const PRICES_URL: &str = "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json";
const PRICES_FRESH: Duration = Duration::from_secs(24 * 3600);
/// Rows are this long, so every time zone's hours and days, quarter-hour offsets included, are whole rows.
const SLICE: u64 = 15 * 60;
/// After a failed download of the price list, the next waits this long, so an offline machine doesn't wait out the timeout on every call.
const RETRY_AFTER: Duration = Duration::from_secs(60);
static FAILED_AT: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
/// What a team box prices a model the price list has no price for at, in USD per token, every
/// model while it has no list at all, so its runs' spend limits fire early rather than never:
/// US$ 30 input and US$ 150 output per million, above every Claude rate in LiteLLM's list (the
/// dearest listed is US$ 27.50 / 137.50 per million). Cache reads take the input rate, cache
/// writes `ONE_HOUR_WRITE` times it.
pub const CEILING_INPUT_USD: f64 = 30e-6;
pub const CEILING_OUTPUT_USD: f64 = 150e-6;
/// What a 1-hour cache write costs, in times the input rate; a 5-minute write takes the list's
/// cache write rate.
const ONE_HOUR_WRITE: f64 = 2.0;
/// What a team box prices a fast-mode row at, in times its standard price, when the list gives its
/// model no fast tier (`Meter::priced`). A deliberate over-estimate until the provider's figure is
/// sourced; a row priced this way costs at least the ceiling rate and shows as the ceiling does.
/// Elsewhere such a row is priced as standard.
pub const FAST_MULTIPLE: f64 = 6.0;
/// A transcript last written this long before the window opens can't hold a line inside it.
const MTIME_SLACK: u64 = 36 * 3600;
/// Bare family names span generations, and `<synthetic>` lines were never billed.
const UNPRICEABLE: [&str; 6] = ["<synthetic>", "synthetic", "opus", "sonnet", "haiku", "fable"];

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Speed {
    Standard,
    Fast,
}

/// A quarter hour's use of one model in one session.
#[derive(Serialize, Debug, PartialEq, schemars::JsonSchema)]
pub struct Row {
    /// Unix time the quarter hour starts.
    pub at: u64,
    pub model: String,
    /// Tells the report's sessions apart, which the page counts.
    pub session: u32,
    /// Claude Code's id of that session, left out when its lines had none.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub session_id: String,
    pub speed: Speed,
    pub input: u64,
    pub cached: u64,
    pub cache_write: u64,
    pub output: u64,
    /// Of `cache_write`, the 1-hour writes.
    #[serde(skip)]
    cache_write_1h: u64,
    /// In USD, per token type; `None` for a model the price list doesn't know.
    pub cost: Option<Cost>,
    /// What fast mode added to `cost`.
    pub premium: f64,
    /// What reading `cached` from the cache saved against sending it as input.
    pub savings: f64,
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Default, schemars::JsonSchema)]
pub struct Cost {
    pub input: f64,
    pub cache_read: f64,
    pub cache_write: f64,
    pub output: f64,
}

impl Cost {
    fn total(self) -> f64 {
        self.input + self.cache_read + self.cache_write + self.output
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rates {
    input: f64,
    output: f64,
    cache_read: f64,
    cache_write: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModelRate {
    standard: Rates,
    fast: Option<Rates>,
}

pub type RateTable = HashMap<String, ModelRate>;

/// A price the user set for a model, in USD per million tokens; cache prices left out are input's.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, schemars::JsonSchema)]
pub struct Price {
    pub input: f64,
    pub output: f64,
    #[serde(default)]
    pub cache_read: Option<f64>,
    #[serde(default)]
    pub cache_write: Option<f64>,
}

impl Price {
    fn rate(&self) -> ModelRate {
        let m = 1e-6;
        let standard = Rates { input: self.input * m, output: self.output * m, cache_read: self.cache_read.unwrap_or(self.input) * m, cache_write: self.cache_write.unwrap_or(self.input) * m };
        ModelRate { standard, fast: None }
    }
}

#[derive(Deserialize)]
struct Line {
    #[serde(rename = "type")]
    kind: String,
    timestamp: Option<String>,
    #[serde(rename = "sessionId", default)]
    session: String,
    #[serde(rename = "requestId")]
    request: Option<String>,
    message: Option<Message>,
}

#[derive(Deserialize)]
struct Message {
    id: Option<String>,
    model: Option<String>,
    usage: Option<Tokens>,
}

#[derive(Deserialize)]
pub(crate) struct Tokens {
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    cache_read_input_tokens: u64,
    #[serde(default)]
    cache_creation_input_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
    cache_creation: Option<CacheCreation>,
    speed: Option<String>,
}

#[derive(Deserialize)]
struct CacheCreation {
    ephemeral_5m_input_tokens: Option<u64>,
    #[serde(default)]
    ephemeral_1h_input_tokens: u64,
}

impl Tokens {
    /// Input, cache reads, 5-minute cache writes, 1-hour cache writes and output. A line with no
    /// split of its cache writes counts them all as 5-minute, one whose split falls short of its
    /// total counts the rest so.
    pub(crate) fn counts(&self) -> [u64; 5] {
        let split = self.cache_creation.as_ref();
        let hour = split.map_or(0, |c| c.ephemeral_1h_input_tokens);
        let five = split.and_then(|c| c.ephemeral_5m_input_tokens).unwrap_or(0).max(self.cache_creation_input_tokens.saturating_sub(hour));
        [self.input_tokens, self.cache_read_input_tokens, five, hour, self.output_tokens]
    }
}

/// Every transcript under each of `projects` with a line at or after `since`, summed per quarter hour,
/// model, session and speed, a mapped model counted as the one `book` maps it to. Claude Code
/// repeats a message's usage on each of its content blocks and copies messages into resumed and
/// forked sessions, so a message counts once, by id and request (`add_line`).
pub fn read(projects: &[PathBuf], since: u64, rates: &RateTable, book: &PriceBook) -> Vec<Row> {
    let targets = book.targets();
    let mut files = vec![];
    for dir in projects {
        walk(dir, since.saturating_sub(MTIME_SLACK), &mut files);
    }
    files.sort();
    let mut seen = HashMap::new();
    let mut sessions: HashMap<String, u32> = HashMap::new();
    // Each index's session id, so a row names the session it counts.
    let mut ids: Vec<String> = vec![];
    let mut sums: HashMap<(u64, String, u32, Speed), [u64; 5]> = HashMap::new();
    for file in files {
        let Ok(f) = std::fs::File::open(&file) else { continue };
        for line in BufReader::new(f).lines().map_while(Result::ok) {
            if !line.contains("\"usage\"") {
                continue;
            }
            let Ok(line) = serde_json::from_str::<Line>(&line) else { continue };
            let Some(message) = line.message.filter(|_| line.kind == "assistant") else { continue };
            let (Some(tokens), Some(model)) = (message.usage, message.model.filter(|m| !m.is_empty() && m != "<synthetic>")) else { continue };
            let Some(at) = line.timestamp.as_deref().and_then(unix_of).filter(|at| *at >= since) else { continue };
            let next = sessions.len() as u32;
            let session = *sessions.entry(line.session).or_insert_with_key(|id| {
                ids.push(id.clone());
                next
            });
            let speed = if tokens.speed.as_deref() == Some("fast") { Speed::Fast } else { Speed::Standard };
            let model = targets.get(model.as_str()).map_or(model, |&target| target.to_owned());
            add_line(&mut seen, &mut sums, (message.id, line.request), (at - at % SLICE, model, session, speed), tokens.counts());
        }
    }
    let mut rows: Vec<Row> = sums
        .into_iter()
        .map(|((at, model, session, speed), [input, cached, five, hour, output])| {
            let mut row = Row { at, model, session, session_id: ids[session as usize].clone(), speed, input, cached, cache_write: five + hour, output, cache_write_1h: hour, cost: None, premium: 0.0, savings: 0.0 };
            price(&mut row, rates, &book.prices);
            row
        })
        .collect();
    rows.sort_by(|a, b| (a.at, &a.model, a.session).cmp(&(b.at, &b.model, b.session)));
    rows
}

/// What a delegated worker has used so far. The limits enforce `cost_usd`; the metrics keep the rest.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, schemars::JsonSchema)]
pub struct TaskUsage {
    /// Input tokens, cache reads and cache writes included.
    pub tokens_in: u64,
    pub tokens_out: u64,
    /// The tokens priced as the Usage page prices them. None while a model the worker used has no price.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    pub wall_ms: u64,
    /// What the worker's Upstash Box cost, for box work.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub box_usd: Option<f64>,
    /// The box time `box_usd` pays for: since the box's previous task ended, or since it was made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub box_ms: Option<u64>,
}

/// The tokens a worker's transcripts used so far, by model and speed, read a little more on each call.
#[derive(Clone, Debug, Default)]
pub struct Meter {
    offsets: HashMap<PathBuf, u64>,
    seen: HashMap<MessageId, ((String, Speed), [u64; 5])>,
    sums: HashMap<(String, Speed), [u64; 5]>,
}

impl Meter {
    /// Reads the whole lines `transcript` and its subagents' transcripts gained since the last
    /// call. True when any of them gained one. A new session's transcript adds to the same sums.
    pub fn advance(&mut self, transcript: &Path) -> std::io::Result<bool> {
        let mut moved = self.read(transcript)?;
        let subagents = std::fs::read_dir(transcript.with_extension("").join("subagents")).into_iter().flatten().flatten();
        for file in subagents.map(|entry| entry.path()).filter(|path| path.extension().is_some_and(|ext| ext == "jsonl")) {
            moved |= self.read(&file).unwrap_or(false);
        }
        Ok(moved)
    }

    fn read(&mut self, file: &Path) -> std::io::Result<bool> {
        use std::io::{Read, Seek, SeekFrom};
        let mut f = std::fs::File::open(file)?;
        // A rewritten file is read again from the start; `seen` keeps its messages from counting twice.
        let offset = self.offsets.get(file).copied().filter(|offset| *offset <= f.metadata().map_or(0, |m| m.len())).unwrap_or(0);
        f.seek(SeekFrom::Start(offset))?;
        let mut bytes = vec![];
        f.read_to_end(&mut bytes)?;
        let whole = bytes.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
        for raw in bytes[..whole].split(|b| *b == b'\n') {
            let Some((id, model, tokens)) = counted_message(raw) else { continue };
            let speed = if tokens.speed.as_deref() == Some("fast") { Speed::Fast } else { Speed::Standard };
            add_line(&mut self.seen, &mut self.sums, id, (model, speed), tokens.counts());
        }
        self.offsets.insert(file.to_owned(), offset + whole as u64);
        Ok(whole > 0)
    }

    pub fn is_empty(&self) -> bool {
        self.sums.is_empty()
    }

    /// The tokens so far, priced with `rates` and the user's `book`. `wall_ms` and `box_usd` are the caller's.
    pub fn usage(&self, rates: &RateTable, book: &PriceBook) -> TaskUsage {
        let mut usage = TaskUsage { cost_usd: Some(0.0), ..TaskUsage::default() };
        for mut row in self.rows(book) {
            price(&mut row, rates, &book.prices);
            usage.tokens_in += row.input + row.cached + row.cache_write;
            usage.tokens_out += row.output;
            usage.cost_usd = match (usage.cost_usd, row.cost) {
                (Some(sum), Some(c)) => Some(sum + c.input + c.cache_read + c.cache_write + c.output),
                _ => None,
            };
        }
        usage
    }

    /// What `usage` prices, as a team box prices it, which must never under-count what the team
    /// pays. A model with no price, or one the list prices at zero or less for input or output, at
    /// the ceiling rate (`CEILING_INPUT_USD`, `CEILING_OUTPUT_USD`) instead of leaving the whole cost
    /// unknown. A fast row whose model has no fast tier (or a listed one at zero or less), at its
    /// standard price times `FAST_MULTIPLE` or the ceiling, whichever is more. The cost, and the
    /// models priced either way.
    pub fn priced(&self, rates: &RateTable, book: &PriceBook) -> (f64, Vec<String>) {
        let (mut usd, mut unpriced) = (0.0, vec![]);
        for row in self.rows(book) {
            let ceiling = (row.input + row.cached) as f64 * CEILING_INPUT_USD + row.cache_write as f64 * ONE_HOUR_WRITE * CEILING_INPUT_USD + row.output as f64 * CEILING_OUTPUT_USD;
            let listed = !book.prices.contains_key(row.model.trim());
            let paid = |r: &Rates| !listed || (r.input > 0.0 && r.output > 0.0);
            let rate = rate_of(&row.model, rates, &book.prices).filter(|r| paid(&r.standard));
            match (rate, row.speed) {
                (Some(r), Speed::Standard) => usd += cost(&row, r.standard).total(),
                (Some(ModelRate { fast: Some(fast), .. }), Speed::Fast) if paid(&fast) => usd += cost(&row, fast).total(),
                (rate, _) => {
                    usd += rate.map_or(ceiling, |r| (cost(&row, r.standard).total() * FAST_MULTIPLE).max(ceiling));
                    unpriced.push(row.model);
                }
            }
        }
        unpriced.sort();
        unpriced.dedup();
        (usd, unpriced)
    }

    /// One unpriced row per model and speed, a mapped model as the one `book` maps it to.
    fn rows<'a>(&'a self, book: &'a PriceBook) -> impl Iterator<Item = Row> + 'a {
        let targets = book.targets();
        self.sums.iter().map(move |((model, speed), &[input, cached, five, hour, output])| {
            let model = targets.get(model.as_str()).map_or(model.clone(), |&target| target.to_owned());
            Row { at: 0, model, session: 0, session_id: String::new(), speed: *speed, input, cached, cache_write: five + hour, output, cache_write_1h: hour, cost: None, premium: 0.0, savings: 0.0 }
        })
    }
}

/// The user's prices and model mappings on a machine, as T3 Code keeps them in its server settings.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, schemars::JsonSchema)]
pub struct PriceBook {
    #[serde(default)]
    pub prices: HashMap<String, Price>,
    /// A model whose usage counts as another's.
    #[serde(default)]
    pub aliases: HashMap<String, String>,
}

impl PriceBook {
    pub fn load(path: Option<&Path>) -> PriceBook {
        path.and_then(|p| std::fs::read(p).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    /// Sets each model's price and mapping, or clears it where the change is `None`.
    pub fn apply(&mut self, prices: HashMap<String, Option<Price>>, aliases: HashMap<String, Option<String>>) -> Result<(), String> {
        for (model, price) in prices {
            let model = model.trim().to_owned();
            if model.is_empty() {
                return Err("a price needs a model ID".into());
            }
            match price {
                Some(p) if [Some(p.input), Some(p.output), p.cache_read, p.cache_write].into_iter().flatten().any(|n| !n.is_finite() || n < 0.0) => {
                    return Err(format!("{model}: prices are numbers of 0 or more"));
                }
                Some(p) => self.prices.insert(model, p),
                None => self.prices.remove(&model),
            };
        }
        for (model, alias) in aliases {
            let model = model.trim().to_owned();
            match alias.map(|a| a.trim().to_owned()) {
                Some(a) if a.is_empty() || a == model => return Err(format!("map {model} to a different model")),
                Some(a) => self.aliases.insert(model, a),
                None => self.aliases.remove(&model),
            };
        }
        Ok(())
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        std::fs::write(path, serde_json::to_vec_pretty(self).unwrap_or_default()).map_err(|e| format!("couldn't save the prices: {e}"))
    }

    /// Each mapped model's final model, following chains; a mapping that loops counts nowhere,
    /// as T3 Code's `resolveModelAliases` does.
    fn targets(&self) -> HashMap<&str, &str> {
        let mut resolved = HashMap::new();
        for model in self.aliases.keys() {
            let mut seen = HashSet::from([model.as_str()]);
            let mut target = self.aliases[model].as_str();
            while let Some(next) = self.aliases.get(target).filter(|_| !seen.contains(target)) {
                seen.insert(target);
                target = next;
            }
            if !self.aliases.contains_key(target) {
                resolved.insert(model.as_str(), target);
            }
        }
        resolved
    }
}

/// The message on a transcript line that `Meter` counts: an assistant line with usage and a model
/// that was billed. Its id and request, its model and its usage; `None` for every other line.
pub(crate) fn counted_message(raw: &[u8]) -> Option<(MessageId, String, Tokens)> {
    if !raw.windows(7).any(|w| w == b"\"usage\"") {
        return None;
    }
    let line = serde_json::from_slice::<Line>(raw).ok()?;
    let message = line.message.filter(|_| line.kind == "assistant")?;
    let (Some(tokens), Some(model)) = (message.usage, message.model.filter(|m| !m.is_empty() && m != "<synthetic>")) else { return None };
    Some(((message.id, line.request), model, tokens))
}

/// A message's id and request.
pub(crate) type MessageId = (Option<String>, Option<String>);

/// Adds a line's `counts` to `sums` under `key`. Claude Code writes a message's usage again on
/// each of its content blocks, and while it streams some of those lines carry partial counts, so
/// the lines of one message count once, at the most each counter of them reached, under the key
/// of its first line. A line with neither id nor request always adds.
pub(crate) fn add_line<K: Clone + Eq + std::hash::Hash>(seen: &mut HashMap<MessageId, (K, [u64; 5])>, sums: &mut HashMap<K, [u64; 5]>, id: MessageId, key: K, counts: [u64; 5]) {
    let (key, add) = match id {
        (None, None) => (key, counts),
        id => match seen.entry(id) {
            std::collections::hash_map::Entry::Vacant(entry) => entry.insert((key, counts)).clone(),
            std::collections::hash_map::Entry::Occupied(mut entry) => {
                let (key, most) = entry.get_mut();
                let mut add = [0; 5];
                for ((most, add), n) in most.iter_mut().zip(&mut add).zip(counts) {
                    *add = n.saturating_sub(*most);
                    *most = (*most).max(n);
                }
                (key.clone(), add)
            }
        },
    };
    for (total, n) in sums.entry(key).or_default().iter_mut().zip(add) {
        *total += n;
    }
}

fn walk(dir: &Path, since: u64, files: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else { continue };
        if meta.is_dir() {
            walk(&path, since, files);
        } else if path.extension().is_some_and(|e| e == "jsonl") && meta.modified().ok().and_then(|m| m.duration_since(UNIX_EPOCH).ok()).is_some_and(|m| m.as_secs() >= since) {
            files.push(path);
        }
    }
}

fn unix_of(iso: &str) -> Option<u64> {
    chrono::DateTime::parse_from_rfc3339(iso).ok().and_then(|t| u64::try_from(t.timestamp()).ok())
}

/// A price the user set for the model wins over the list's, even for a name the list can't price.
/// A fast row whose model has no fast tier is priced as standard.
fn price(row: &mut Row, table: &RateTable, prices: &HashMap<String, Price>) {
    let Some(rate) = rate_of(&row.model, table, prices) else { return };
    let rates = match row.speed {
        Speed::Fast => rate.fast.unwrap_or(rate.standard),
        Speed::Standard => rate.standard,
    };
    let listed = cost(row, rates);
    row.premium = if row.speed == Speed::Standard { 0.0 } else { listed.total() - cost(row, rate.standard).total() };
    row.savings = row.cached as f64 * (rates.input - rates.cache_read);
    row.cost = Some(listed);
}

fn rate_of(model: &str, table: &RateTable, prices: &HashMap<String, Price>) -> Option<ModelRate> {
    prices.get(model.trim()).map(Price::rate).or_else(|| lookup(table, model))
}

fn cost(row: &Row, r: Rates) -> Cost {
    Cost {
        input: row.input as f64 * r.input,
        cache_read: row.cached as f64 * r.cache_read,
        cache_write: (row.cache_write - row.cache_write_1h) as f64 * r.cache_write + row.cache_write_1h as f64 * ONE_HOUR_WRITE * r.input,
        output: row.output as f64 * r.output,
    }
}

/// Whether `price` would price `model`: the user's book first, then the downloaded table, with
/// the book's aliases applied. The dispatch guard and the meter agree with `price` through this,
/// so a model they let run is one `price` prices, model for model.
pub fn priced(model: &str, book: &PriceBook, table: &RateTable) -> bool {
    let targets = book.targets();
    let model = model.trim();
    let target = targets.get(model).map_or(model, |&target| target);
    book.prices.get(target).is_some() || lookup(table, target).is_some()
}

fn lookup(table: &RateTable, model: &str) -> Option<ModelRate> {
    let key = model.trim().to_lowercase();
    let key = key.split('[').next().unwrap_or_default();
    let bare = key.rsplit('/').next().unwrap_or_default();
    if bare.is_empty() || UNPRICEABLE.contains(&bare) {
        return None;
    }
    // Antigravity names a model without the "preview" that the price list has it under.
    table.get(key).or_else(|| table.get(&format!("{key}-preview"))).copied()
}

fn number(entry: &Value, key: &str) -> Option<f64> {
    entry.get(key)?.as_f64().filter(|n| n.is_finite())
}

/// A tier's rates; a cache price the tier leaves out follows the standard tier's ratio to input,
/// or else is input's, since a model priced as if cached input were free would under-report.
fn tier_rates(entry: &Value, suffix: &str, standard: Option<Rates>) -> Option<Rates> {
    let input = number(entry, &format!("input_cost_per_token{suffix}"))?;
    let output = number(entry, &format!("output_cost_per_token{suffix}"))?;
    let cache = |name: &str, pick: fn(&Rates) -> f64| {
        number(entry, &format!("{name}{suffix}")).unwrap_or_else(|| match standard {
            Some(s) if s.input > 0.0 => pick(&s) / s.input * input,
            _ => input,
        })
    };
    Some(Rates { input, output, cache_read: cache("cache_read_input_token_cost", |r| r.cache_read), cache_write: cache("cache_creation_input_token_cost", |r| r.cache_write) })
}

/// LiteLLM's price list as a table, with each `provider/model` also under its bare name when no
/// other entry claims that name at another price. A bare Gemini name (`gemini-…`) that Google lists
/// as `gemini/<name>` counts only Google's own entries, `gemini/` and `vertex_ai/`, so resellers'
/// prices can't price it, and it stays unpriced when those two differ.
pub fn parse_rates(document: &Value) -> RateTable {
    let mut table = RateTable::new();
    let Some(entries) = document.as_object() else { return table };
    for (name, entry) in entries {
        let Some(standard) = tier_rates(entry, "", None) else { continue };
        let key = name.trim().to_lowercase();
        if key.is_empty() {
            continue;
        }
        let multiple = entry.get("provider_specific_entry").and_then(|s| number(s, "fast")).filter(|m| *m > 0.0);
        let fast = match multiple {
            Some(m) => Some(Rates { input: standard.input * m, output: standard.output * m, cache_read: standard.cache_read * m, cache_write: standard.cache_write * m }),
            None => tier_rates(entry, "_priority", Some(standard)),
        };
        table.insert(key, ModelRate { standard, fast });
    }
    let mut aliases: HashMap<String, Option<ModelRate>> = HashMap::new();
    for (key, rate) in &table {
        let bare = key.rsplit('/').next().unwrap_or_default();
        let google = bare.starts_with("gemini-") && table.contains_key(&format!("gemini/{bare}"));
        let google_entry = key == &format!("gemini/{bare}") || key == &format!("vertex_ai/{bare}");
        if bare.is_empty() || bare == key || table.contains_key(bare) || (google && !google_entry) {
            continue;
        }
        aliases.entry(bare.to_owned()).and_modify(|held| if held.is_some_and(|h| h != *rate) { *held = None }).or_insert(Some(*rate));
    }
    table.extend(aliases.into_iter().filter_map(|(alias, rate)| Some((alias, rate?))));
    table
}

/// The price list, from `cache` while it is a day old at most, else downloaded into it. A failed
/// download falls back to a stale copy, then to no prices, which leaves every model unpriced.
pub fn rates(cache: Option<&Path>) -> RateTable {
    let fresh = |path: &Path| {
        std::fs::metadata(path).ok()?.modified().ok().filter(|m| SystemTime::now().duration_since(*m).unwrap_or_default() < PRICES_FRESH)?;
        std::fs::read(path).ok()
    };
    let body = cache.and_then(fresh).or_else(|| {
        if FAILED_AT.lock().unwrap().is_some_and(|at| at.elapsed() < RETRY_AFTER) {
            return None;
        }
        let body = download();
        *FAILED_AT.lock().unwrap() = body.is_none().then(std::time::Instant::now);
        let body = body?;
        if let Some(path) = cache {
            let _ = std::fs::write(path, &body);
        }
        Some(body)
    });
    let body = body.or_else(|| std::fs::read(cache?).ok());
    body.and_then(|b| serde_json::from_slice::<Value>(&b).ok()).map(|doc| parse_rates(&doc)).unwrap_or_default()
}

/// The price list as `download` gets it, never read from or written to a file; none when the
/// download fails. The caller spaces its tries (`Machine::meter_rates_at`).
pub fn downloaded(download: fn() -> Option<Vec<u8>>) -> RateTable {
    download().and_then(|body| serde_json::from_slice::<Value>(&body).ok()).map(|doc| parse_rates(&doc)).unwrap_or_default()
}

pub(crate) fn download() -> Option<Vec<u8>> {
    let body = reqwest::blocking::Client::builder().timeout(Duration::from_secs(10)).build().ok()?.get(PRICES_URL).send().ok()?.error_for_status().ok()?.bytes().ok()?.to_vec();
    serde_json::from_slice::<Value>(&body).ok()?;
    Some(body)
}

/// A plan's rate-limit window, as T3 Code's `ServerProviderUsageWindow`.
#[derive(Serialize, Debug, PartialEq, schemars::JsonSchema)]
pub struct PlanWindow {
    pub id: String,
    /// `session`, `weekly` or `monthly`.
    pub kind: &'static str,
    pub label: String,
    /// Percent of the window used, 0 to 100.
    pub used: f64,
    pub resets_at: Option<u64>,
    /// How long the window runs, for its pace; a spend budget has none.
    pub minutes: Option<u64>,
}

/// The account claude is signed in with and its plan's windows, from claude's own `/usage` check.
#[derive(Serialize, Debug, Default, PartialEq, schemars::JsonSchema)]
pub struct Limits {
    pub email: Option<String>,
    pub plan: Option<String>,
    pub windows: Vec<PlanWindow>,
    /// Why there are no windows, as T3 Code words it.
    pub unavailable: Option<String>,
}

const LIMITS_TIMEOUT: Duration = Duration::from_secs(25);

/// Asks a `claude` that never gets a prompt for its account and plan limits over the SDK's control
/// protocol, as T3 Code's capability probe does, without hooks, MCP servers or a saved session.
/// `env` is all it starts with: the built-in account's home, when the user exported one.
pub fn limits(claude: &Path, home: &Path, env: &[(String, String)], path: Option<&str>) -> Result<Limits, String> {
    use std::io::Write;
    use std::process::Stdio;
    let mut command = crate::process::command(claude);
    command
        .args(["-p", "--output-format", "stream-json", "--verbose", "--input-format", "stream-json", "--no-session-persistence", "--strict-mcp-config", "--tools", ""])
        .args(["--settings", r#"{"disableAllHooks":true}"#])
        .env("ENABLE_CLAUDEAI_MCP_SERVERS", "false")
        .env("CLAUDE_CODE_AUTO_CONNECT_IDE", "0")
        .env("CLAUDE_CODE_IDE_SKIP_AUTO_INSTALL", "1")
        .current_dir(home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    crate::machine::ChildEnv::new(&[], env.to_vec()).apply(&mut command);
    if let Some(path) = path {
        command.env("PATH", path);
    }
    let mut child = command.spawn().map_err(|e| format!("couldn't run claude: {e}"))?;
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel::<Value>();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                if v["type"] == "control_response" && tx.send(v).is_err() {
                    break;
                }
            }
        }
    });
    let deadline = std::time::Instant::now() + LIMITS_TIMEOUT;
    let mut ask = |id: &str, request: Value| -> Result<Value, String> {
        let line = serde_json::json!({ "type": "control_request", "request_id": id, "request": request });
        writeln!(stdin, "{line}").map_err(|e| format!("claude closed: {e}"))?;
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            let answer = rx.recv_timeout(left).map_err(|_| "claude didn't answer in time".to_owned())?;
            let response = &answer["response"];
            if response["request_id"] != id {
                continue;
            }
            if response["subtype"] == "error" {
                return Err(format!("claude: {}", response["error"].as_str().unwrap_or("error")));
            }
            return Ok(response["response"].clone());
        }
    };
    let answers = ask("init", serde_json::json!({ "subtype": "initialize" })).and_then(|init| Ok((init, ask("usage", serde_json::json!({ "subtype": "get_usage", "skip_behaviors": true }))?)));
    let _ = child.kill();
    let _ = child.wait();
    let (init, usage) = answers?;
    Ok(limits_of(&init, &usage))
}

/// T3 Code's `claudeUsageResponseToLimits`: the session and weekly windows, the per-model weekly
/// ones, and the monthly spend budget, with the plan named as its `formatClaudeSubscriptionAuthLabel` does.
fn limits_of(init: &Value, usage: &Value) -> Limits {
    let account = &init["account"];
    let text = |v: &Value| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
    let api_key = account["tokenSource"].as_str().or(account["apiKeySource"].as_str()).is_some_and(|s| {
        let s = s.to_lowercase().replace([' ', '_', '-'], "");
        s == "apikey" || s == "anthropicapikey" || s == "anthropicauthtoken"
    });
    let subscription = text(&account["subscriptionType"]).or_else(|| text(&usage["subscription_type"]));
    let plan = if api_key { Some("Claude API Key".to_owned()) } else { subscription.as_deref().map(plan_label) };
    let mut limits = Limits { email: text(&account["email"]), plan, ..Limits::default() };
    let rates = &usage["rate_limits"];
    if usage["rate_limits_available"] != true || !rates.is_object() {
        let available = usage["rate_limits_available"] == true;
        limits.unavailable = Some(if available { "Could not read limits." } else { "This account has no subscription limits." }.to_owned());
        return limits;
    }
    let clamp = |n: f64| if n.is_finite() { n.clamp(0.0, 100.0) } else { 0.0 };
    let resets = |v: &Value| v.as_str().and_then(unix_of);
    for (id, kind, label, minutes) in [("five_hour", "session", "Session", 300), ("seven_day", "weekly", "Weekly", 10080)] {
        if let Some(used) = rates[id]["utilization"].as_f64() {
            limits.windows.push(PlanWindow { id: id.into(), kind, label: label.into(), used: clamp(used), resets_at: resets(&rates[id]["resets_at"]), minutes: Some(minutes) });
        }
    }
    for scoped in rates["model_scoped"].as_array().into_iter().flatten() {
        let (Some(name), Some(used)) = (scoped["display_name"].as_str(), scoped["utilization"].as_f64()) else { continue };
        let id = format!("seven_day_{}", name.to_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join("_"));
        limits.windows.push(PlanWindow { id, kind: "weekly", label: format!("Weekly · {name}"), used: clamp(used), resets_at: resets(&scoped["resets_at"]), minutes: Some(10080) });
    }
    if let Some(used) = spend_percent(rates) {
        limits.windows.push(PlanWindow { id: "monthly_spend".into(), kind: "monthly", label: "Monthly spend".into(), used: clamp(used), resets_at: None, minutes: None });
    }
    if limits.windows.is_empty() {
        limits.unavailable = Some("No limits reported.".into());
    }
    limits
}

fn spend_percent(rates: &Value) -> Option<f64> {
    let ratio = |used: Option<f64>, limit: Option<f64>| match (used, limit) {
        (Some(u), Some(l)) if u >= 0.0 && l > 0.0 => Some(u / l * 100.0),
        _ => None,
    };
    let spend = &rates["spend"];
    let currency = |m: &Value| m["currency"].as_str().map(str::trim).filter(|c| !c.is_empty()).map(str::to_owned);
    if spend["enabled"] == true && currency(&spend["used"]).is_some() && currency(&spend["used"]) == currency(&spend["limit"]) && spend["used"]["exponent"] == spend["limit"]["exponent"] {
        if let Some(p) = ratio(spend["used"]["amount_minor"].as_f64(), spend["limit"]["amount_minor"].as_f64()) {
            return Some(p);
        }
    }
    let extra = &rates["extra_usage"];
    if extra["is_enabled"] != true {
        return None;
    }
    ratio(extra["used_credits"].as_f64(), extra["monthly_limit"].as_f64()).or(extra["utilization"].as_f64()).filter(|p| p.is_finite() && *p >= 0.0)
}

fn plan_label(subscription: &str) -> String {
    let normalized = subscription.to_lowercase().replace([' ', '_', '-'], "");
    let known = match normalized.as_str() {
        "claudemaxsubscription" | "max" | "maxplan" => Some("Max"),
        "claudemax5xsubscription" | "max5" => Some("Max 5x"),
        "claudemax20xsubscription" | "max20" => Some("Max 20x"),
        "claudeenterprisesubscription" | "enterprise" => Some("Enterprise"),
        "claudeteamsubscription" | "team" => Some("Team"),
        "claudeprosubscription" | "pro" => Some("Pro"),
        "claudefreesubscription" | "free" => Some("Free"),
        _ => None,
    };
    let label = known.map(str::to_owned).unwrap_or_else(|| {
        subscription.split([' ', '_', '-']).filter(|w| !w.is_empty()).map(|w| w[..1].to_uppercase() + &w[1..].to_lowercase()).collect::<Vec<_>>().join(" ")
    });
    let normalized = label.to_lowercase().replace([' ', '_', '-'], "");
    match (normalized.starts_with("claude"), normalized.ends_with("subscription")) {
        (true, true) => label,
        (true, false) => format!("{label} Subscription"),
        (false, true) => format!("Claude {label}"),
        (false, false) => format!("Claude {label} Subscription"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn table() -> RateTable {
        parse_rates(&json!({
            "claude-opus-5-5": { "input_cost_per_token": 5e-6, "output_cost_per_token": 25e-6, "cache_read_input_token_cost": 0.5e-6, "cache_creation_input_token_cost": 6.25e-6,
                "provider_specific_entry": { "fast": 2.0 } },
            "anthropic/claude-haiku-5": { "input_cost_per_token": 1e-6, "output_cost_per_token": 5e-6 },
            "half-priced": { "input_cost_per_token": 1e-6 },
            "gemini-3.1-pro-preview": { "input_cost_per_token": 2e-6, "output_cost_per_token": 12e-6 },
        }))
    }

    fn assistant(id: &str, request: &str, session: &str, at: &str, model: &str, usage: Value) -> String {
        json!({ "type": "assistant", "timestamp": at, "sessionId": session, "requestId": request, "message": { "id": id, "model": model, "role": "assistant", "content": [], "usage": usage } }).to_string()
    }

    #[test]
    fn the_guard_accepts_exactly_the_models_price_prices() {
        let mut book = PriceBook::default();
        book.prices.insert("my-own-model".to_owned(), Price { input: 1.0, output: 2.0, cache_read: None, cache_write: None });
        book.aliases.insert("my-alias".to_owned(), "claude-opus-5-5".to_owned());
        book.aliases.insert("my-dead-alias".to_owned(), "nowhere".to_owned());
        let table = table();
        for model in ["claude-opus-5-5", "anthropic/claude-haiku-5", "claude-haiku-5", "half-priced", "my-own-model", "My-Own-Model ", "my-alias", "claude-opus-5-5[1m]", "opus", "glm-5.3", "", "my-dead-alias"] {
            let targets = book.targets();
            let target = targets.get(model.trim()).map_or(model.trim(), |&target| target).to_owned();
            let mut row = Row { at: 0, model: target, session: 0, session_id: String::new(), speed: Speed::Standard, input: 1, cached: 0, cache_write: 0, output: 1, cache_write_1h: 0, cost: None, premium: 0.0, savings: 0.0 };
            price(&mut row, &table, &book.prices);
            assert_eq!(row.cost.is_some(), priced(model, &book, &table), "{model}: the guard and price() disagree");
        }
        assert!(priced("my-own-model", &book, &table) && priced("claude-opus-5-5", &PriceBook::default(), &table), "a model priced only in the book, and one priced only in the table, are both admitted");
        assert!(!priced("glm-5.3", &book, &table), "an unpriced model is not");
        assert!(priced("gemini-3.1-pro", &book, &table), "a model the list has only as a preview is");
    }

    #[test]
    fn a_meter_prices_what_a_transcript_gained_and_counts_each_message_once() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("s.jsonl");
        let usage = json!({ "input_tokens": 1000, "cache_read_input_tokens": 10_000, "cache_creation_input_tokens": 0, "output_tokens": 2000 });
        let first = [assistant("m1", "r1", "s", "2026-11-09T10:00:00Z", "claude-opus-5-5", usage.clone()), assistant("m1", "r1", "s", "2026-11-09T10:00:01Z", "claude-opus-5-5", usage.clone())];
        std::fs::write(&file, format!("{}\n{}\n{{\"type\":\"assistant\",\"message\":{{\"usage\"", first[0], first[1])).unwrap();
        let mut meter = Meter::default();
        meter.advance(&file).unwrap();
        let once = meter.usage(&table(), &PriceBook::default());
        assert_eq!((once.tokens_in, once.tokens_out), (11_000, 2000), "the repeated block and the half line count nothing");
        assert!((once.cost_usd.unwrap() - 0.06).abs() < 1e-9, "1000 x $5/M + 10000 x $0.5/M + 2000 x $25/M is $0.06, got {:?}", once.cost_usd);

        let mut more = std::fs::OpenOptions::new().append(true).open(&file).unwrap();
        std::io::Write::write_all(&mut more, format!("\n{}\n", assistant("m2", "r2", "s", "2026-11-09T10:01:00Z", "glm-5.3", usage)).as_bytes()).unwrap();
        meter.advance(&file).unwrap();
        let twice = meter.usage(&table(), &PriceBook::default());
        assert_eq!((twice.tokens_in, twice.tokens_out, twice.cost_usd), (22_000, 4000, None), "a model with no price leaves the cost unknown");
        let priced = PriceBook { prices: HashMap::from([("glm-5.3".to_owned(), Price { input: 1.0, output: 2.0, cache_read: Some(0.1), cache_write: None })]), ..PriceBook::default() };
        assert!((meter.usage(&table(), &priced).cost_usd.unwrap() - 0.066).abs() < 1e-9, "the user's own price counts");
    }

    /// What a meter answers for one transcript line of `model`: 1000 input, 10000 cached and 2000 output tokens.
    fn cost_of(model: &str, rates: &RateTable, book: &PriceBook) -> Option<f64> {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("s.jsonl");
        let usage = json!({ "input_tokens": 1000, "cache_read_input_tokens": 10_000, "cache_creation_input_tokens": 0, "output_tokens": 2000 });
        std::fs::write(&file, format!("{}\n", assistant("m1", "r1", "s", "2026-11-09T10:00:00Z", model, usage))).unwrap();
        let mut meter = Meter::default();
        meter.advance(&file).unwrap();
        meter.usage(rates, book).cost_usd
    }

    #[test]
    fn a_bare_gemini_name_takes_the_price_googles_own_entries_list() {
        // Neon: the resellers list Google's rates, and only Google's two entries also list the priority tier.
        let neon = parse_rates(&json!({
            "gemini/gemini-4-neon": { "input_cost_per_token": 3e-6, "output_cost_per_token": 1.5e-5, "cache_read_input_token_cost": 1.5e-7,
                "input_cost_per_token_priority": 5.4e-6, "output_cost_per_token_priority": 2.7e-5 },
            "vertex_ai/gemini-4-neon": { "input_cost_per_token": 3e-6, "output_cost_per_token": 1.5e-5, "cache_read_input_token_cost": 1.5e-7,
                "input_cost_per_token_priority": 5.4e-6, "output_cost_per_token_priority": 2.7e-5 },
            "perplexity/google/gemini-4-neon": { "input_cost_per_token": 3e-6, "output_cost_per_token": 1.5e-5, "cache_read_input_token_cost": 1.5e-7 },
            "perplexity_orchestrator/google/gemini-4-neon": { "input_cost_per_token": 3e-6, "output_cost_per_token": 1.5e-5, "cache_read_input_token_cost": 1.5e-7 },
            "github_copilot/gemini-4-neon": { "input_cost_per_token": 3e-6, "output_cost_per_token": 1.5e-5, "cache_read_input_token_cost": 1.5e-7 },
        }));
        // Carbon: the resellers list cheaper rates than Google, so Google's price is the one that counts.
        let carbon = parse_rates(&json!({
            "gemini/gemini-4-carbon": { "input_cost_per_token": 4e-6, "output_cost_per_token": 2e-5, "cache_read_input_token_cost": 2e-7,
                "input_cost_per_token_priority": 7.2e-6, "output_cost_per_token_priority": 3.6e-5 },
            "vertex_ai/gemini-4-carbon": { "input_cost_per_token": 4e-6, "output_cost_per_token": 2e-5, "cache_read_input_token_cost": 2e-7,
                "input_cost_per_token_priority": 7.2e-6, "output_cost_per_token_priority": 3.6e-5 },
            "perplexity/google/gemini-4-carbon": { "input_cost_per_token": 2e-6, "output_cost_per_token": 1e-5, "cache_read_input_token_cost": 1e-7 },
            "gmi/google/gemini-4-carbon": { "input_cost_per_token": 2e-6, "output_cost_per_token": 1e-5, "cache_read_input_token_cost": 1e-7 },
        }));
        // Neon: 1000 x $3/M + 10000 x $0.15/M + 2000 x $15/M = 0.0345. Carbon: 1000 x $4/M + 10000 x $0.2/M + 2000 x $20/M = 0.046.
        let mut misses = Vec::new();
        for (name, rates, expected) in [("neon", &neon, 0.0345), ("carbon", &carbon, 0.046)] {
            let model = format!("gemini-4-{name}");
            let cost = cost_of(&model, rates, &PriceBook::default());
            if !priced(&model, &PriceBook::default(), rates) || !cost.is_some_and(|c| (c - expected).abs() < 1e-9) {
                misses.push(format!("{model}: expected ${expected}, got {cost:?}"));
            }
        }
        assert!(misses.is_empty(), "a bare Gemini name takes Google's listed price: {misses:#?}");

        let mut book = PriceBook::default();
        book.prices.insert("gemini-4-carbon".to_owned(), Price { input: 1.0, output: 2.0, cache_read: Some(0.1), cache_write: None });
        // The user's $1/M + 10000 x $0.1/M + 2000 x $2/M = 0.006.
        assert!(cost_of("gemini-4-carbon", &carbon, &book).is_some_and(|c| (c - 0.006).abs() < 1e-9), "the user's own price for the bare name wins over the list's");
    }

    #[test]
    fn a_name_stays_unpriced_when_the_entries_that_name_it_disagree() {
        // Google's own two entries differ, and the reseller that agrees with one of them does not settle it.
        let argon = parse_rates(&json!({
            "gemini/gemini-4-argon": { "input_cost_per_token": 4e-6, "output_cost_per_token": 2e-5 },
            "vertex_ai/gemini-4-argon": { "input_cost_per_token": 5e-6, "output_cost_per_token": 2.5e-5 },
            "github_copilot/gemini-4-argon": { "input_cost_per_token": 4e-6, "output_cost_per_token": 2e-5 },
        }));
        // Only resellers list it, and they disagree.
        let hydrogen = parse_rates(&json!({
            "perplexity/google/gemini-4-hydrogen": { "input_cost_per_token": 2e-6, "output_cost_per_token": 1e-5 },
            "github_copilot/gemini-4-hydrogen": { "input_cost_per_token": 3e-6, "output_cost_per_token": 1.5e-5 },
        }));
        // Not Gemini: two providers at different prices.
        let acme = parse_rates(&json!({
            "zai/acme-model": { "input_cost_per_token": 1e-6, "output_cost_per_token": 5e-6 },
            "openrouter/acme-model": { "input_cost_per_token": 2e-6, "output_cost_per_token": 1e-5 },
        }));
        let book = PriceBook::default();
        for (model, rates) in [("gemini-4-argon", &argon), ("gemini-4-hydrogen", &hydrogen), ("acme-model", &acme)] {
            assert!(!priced(model, &book, rates), "{model} has no price the list agrees on");
            assert_eq!(cost_of(model, rates, &book), None, "{model} costs nothing it cannot price");
        }
    }

    #[test]
    fn a_fast_row_with_no_fast_tier_costs_the_multiple_at_least_the_ceiling_and_counts_as_unpriced() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("s.jsonl");
        let fast = json!({ "input_tokens": 0, "output_tokens": 1_000_000, "speed": "fast" });
        let lines = [
            assistant("m1", "r1", "s", "2026-11-09T10:00:00Z", "claude-opus-5-5", fast.clone()),
            assistant("m2", "r2", "s", "2026-11-09T10:00:01Z", "claude-haiku-5", fast.clone()),
            assistant("m3", "r3", "s", "2026-11-09T10:00:02Z", "dear-model", fast),
        ];
        std::fs::write(&file, lines.join("\n") + "\n").unwrap();
        let mut meter = Meter::default();
        meter.advance(&file).unwrap();
        let mut rates = table();
        rates.extend(parse_rates(&json!({ "dear-model": { "input_cost_per_token": 10e-6, "output_cost_per_token": 50e-6 } })));
        let (usd, unpriced) = meter.priced(&rates, &PriceBook::default());
        // Opus's listed fast tier: US$ 50. Haiku: 5 x FAST_MULTIPLE is under the ceiling's 150, so 150.
        // The dear model: 50 x FAST_MULTIPLE, over the ceiling.
        let expected = 50.0 + 150.0_f64.max(5.0 * FAST_MULTIPLE) + (50.0 * FAST_MULTIPLE).max(150.0);
        assert!((usd - expected).abs() < 1e-6, "expected {expected}, got {usd}");
        assert_eq!(unpriced, ["claude-haiku-5", "dear-model"], "a fast row priced by the multiple shows as the ceiling does");
    }

    #[test]
    fn a_personal_machine_prices_a_fast_row_with_no_fast_tier_as_standard_and_a_team_box_over_estimates_it() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("s.jsonl");
        let fast = json!({ "input_tokens": 0, "output_tokens": 1_000_000, "speed": "fast" });
        std::fs::write(&file, format!("{}\n", assistant("m1", "r1", "s", "2026-11-09T10:00:00Z", "claude-haiku-5", fast))).unwrap();
        let mut meter = Meter::default();
        meter.advance(&file).unwrap();
        let book = PriceBook::default();
        // Haiku's standard output rate is US$ 5 per million; 5 x FAST_MULTIPLE is under the ceiling's 150.
        assert_eq!(meter.usage(&table(), &book).cost_usd.map(|usd| (usd * 100.0).round()), Some(500.0), "personal: the standard rate");
        let (usd, unpriced) = meter.priced(&table(), &book);
        assert_eq!(((usd * 100.0).round(), unpriced), (15_000.0, vec!["claude-haiku-5".to_owned()]), "team box: the ceiling");
    }

    #[test]
    fn a_personal_machine_prices_a_model_listed_at_zero_at_zero_and_a_team_box_at_the_ceiling() {
        let rates = parse_rates(&json!({ "zero-model": { "input_cost_per_token": 0.0, "output_cost_per_token": 0.0 } }));
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("s.jsonl");
        let usage = json!({ "input_tokens": 1_000_000, "output_tokens": 1_000_000 });
        std::fs::write(&file, format!("{}\n", assistant("m1", "r1", "s", "2026-11-09T10:00:00Z", "zero-model", usage))).unwrap();
        let mut meter = Meter::default();
        meter.advance(&file).unwrap();
        let book = PriceBook::default();
        assert!(priced("zero-model", &book, &rates), "the dispatch guard lets it run");
        assert_eq!(meter.usage(&rates, &book).cost_usd, Some(0.0), "personal: free");
        let (usd, unpriced) = meter.priced(&rates, &book);
        assert_eq!(((usd * 100.0).round(), unpriced), (18_000.0, vec!["zero-model".to_owned()]), "team box: US$ 30 input and US$ 150 output");
    }

    #[test]
    fn a_model_whose_input_or_output_rate_is_not_above_zero_takes_the_ceiling_on_a_team_box() {
        let rates = parse_rates(&json!({
            "zero-model": { "input_cost_per_token": 0.0, "output_cost_per_token": 0.0 },
            "free-output": { "input_cost_per_token": 3e-6, "output_cost_per_token": 0.0 },
            "negative-input": { "input_cost_per_token": -3e-6, "output_cost_per_token": 15e-6 },
        }));
        for model in ["zero-model", "free-output", "negative-input"] {
            assert!(lookup(&rates, model).is_some(), "{model} is priced outside a team box");
        }
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("s.jsonl");
        let usage = json!({ "input_tokens": 0, "output_tokens": 1_000_000 });
        std::fs::write(&file, format!("{}\n", assistant("m1", "r1", "s", "2026-11-09T10:00:00Z", "negative-input", usage))).unwrap();
        let mut meter = Meter::default();
        meter.advance(&file).unwrap();
        let (usd, unpriced) = meter.priced(&rates, &PriceBook::default());
        assert_eq!(((usd * 100.0).round(), unpriced), (15_000.0, vec!["negative-input".to_owned()]), "a million output tokens at the ceiling's US$ 150");
    }

    #[test]
    fn a_one_hour_cache_write_costs_twice_the_input_rate_and_the_ceilings_cache_writes_twice_its_input() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("s.jsonl");
        let split = |model: &str, id: &str| {
            let usage = json!({ "input_tokens": 0, "output_tokens": 0, "cache_creation_input_tokens": 3_000_000, "cache_creation": { "ephemeral_5m_input_tokens": 1_000_000, "ephemeral_1h_input_tokens": 2_000_000 } });
            assistant(id, id, "s", "2026-11-09T10:00:00Z", model, usage)
        };
        let total_only = assistant("m2", "m2", "s", "2026-11-09T10:00:01Z", "claude-haiku-5", json!({ "input_tokens": 0, "output_tokens": 0, "cache_creation_input_tokens": 1_000_000 }));
        std::fs::write(&file, format!("{}\n{total_only}\n", split("claude-haiku-5", "m1"))).unwrap();
        let mut meter = Meter::default();
        meter.advance(&file).unwrap();
        let used = meter.usage(&table(), &PriceBook::default());
        // Haiku's cache writes take its US$ 1 input rate: 2 million at the 5-minute rate (the split's
        // and the line with no split), 2 million at twice that.
        assert_eq!((used.tokens_in, used.cost_usd.map(|usd| (usd * 100.0).round())), (4_000_000, Some(600.0)));

        let unlisted = dir.path().join("u.jsonl");
        std::fs::write(&unlisted, format!("{}\n", split("claude-unlisted-1", "m3"))).unwrap();
        let mut meter = Meter::default();
        meter.advance(&unlisted).unwrap();
        let (usd, unpriced) = meter.priced(&table(), &PriceBook::default());
        assert_eq!(((usd * 100.0).round(), unpriced), (18_000.0, vec!["claude-unlisted-1".to_owned()]), "3 million cache writes at twice the ceiling's US$ 30");
    }

    #[test]
    fn a_meter_keeps_the_most_each_line_of_one_message_reports_counted_once() {
        // A message streamed in parts: its first line, written before it stopped, carries a
        // partial output count, and a later line of the same message and request carries more.
        let fixture = include_str!("../tests/fixtures/delegate/claude-background-agent.jsonl");
        let lines: Vec<&str> = fixture.lines().collect();
        let (partial, mut later): (Value, Value) = (serde_json::from_str(lines[1]).unwrap(), serde_json::from_str(lines[2]).unwrap());
        assert_eq!((&partial["message"]["id"], &partial["message"]["stop_reason"], &partial["message"]["usage"]["output_tokens"]), (&later["message"]["id"], &Value::Null, &json!(5)));
        later["message"]["usage"]["output_tokens"] = json!(412);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("s.jsonl");
        std::fs::write(&file, format!("{partial}\n")).unwrap();
        let mut meter = Meter::default();
        meter.advance(&file).unwrap();
        let mut more = std::fs::OpenOptions::new().append(true).open(&file).unwrap();
        std::io::Write::write_all(&mut more, format!("{later}\n{partial}\n").as_bytes()).unwrap();
        meter.advance(&file).unwrap();
        let used = meter.usage(&RateTable::new(), &PriceBook::default());
        assert_eq!((used.tokens_in, used.tokens_out), (2 + 11_382 + 27_175, 412), "the larger output count, once; the input counts once");
    }

    #[test]
    fn the_ceiling_prices_input_cache_reads_and_cache_writes_besides_output() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("s.jsonl");
        let usage = json!({ "input_tokens": 1_000_000, "cache_read_input_tokens": 2_000_000, "cache_creation_input_tokens": 3_000_000, "output_tokens": 1_000_000 });
        std::fs::write(&file, format!("{}\n", assistant("m1", "r1", "s", "2026-11-09T10:00:00Z", "claude-unlisted-1", usage))).unwrap();
        let mut meter = Meter::default();
        meter.advance(&file).unwrap();
        let (usd, _) = meter.priced(&table(), &PriceBook::default());
        // Input and cache reads at US$ 30 per million, cache writes at twice that, output at 150.
        assert_eq!((usd * 100.0).round(), (30.0 + 60.0 + 180.0 + 150.0) * 100.0);
    }

    #[test]
    fn a_meter_counts_the_subagents_and_keeps_the_total_across_a_new_session() {
        let dir = tempfile::tempdir().unwrap();
        let usage = |output: u64| json!({ "input_tokens": 0, "output_tokens": output });
        let first = dir.path().join("s1.jsonl");
        std::fs::write(&first, format!("{}\n", assistant("m1", "r1", "s1", "2026-11-09T10:00:00Z", "claude-opus-5-5", usage(100)))).unwrap();
        let mut meter = Meter::default();
        assert!(meter.advance(&first).unwrap());
        assert!(!meter.advance(&first).unwrap(), "nothing new was written");

        std::fs::create_dir_all(dir.path().join("s1/subagents")).unwrap();
        let agent = dir.path().join("s1/subagents/agent-a1.jsonl");
        std::fs::write(&agent, format!("{}\n", assistant("m2", "r2", "s1", "2026-11-09T10:01:00Z", "claude-opus-5-5", usage(1000)))).unwrap();
        assert!(meter.advance(&first).unwrap(), "the subagent's transcript gained a line");
        assert_eq!(meter.usage(&table(), &PriceBook::default()).tokens_out, 1100);

        let second = dir.path().join("s2.jsonl");
        std::fs::write(&second, format!("{}\n", assistant("m3", "r3", "s2", "2026-11-09T10:02:00Z", "claude-opus-5-5", usage(10)))).unwrap();
        meter.advance(&second).unwrap();
        assert_eq!(meter.usage(&table(), &PriceBook::default()).tokens_out, 1110, "/clear starts a new transcript, not a new total");
    }

    #[test]
    fn sums_each_message_once_per_hour_model_and_session() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("-repo");
        std::fs::create_dir_all(project.join("s1/subagents")).unwrap();
        let usage = json!({ "input_tokens": 2, "cache_read_input_tokens": 1000, "cache_creation_input_tokens": 100, "output_tokens": 50, "speed": "standard" });
        let lines = [
            assistant("m1", "r1", "s1", "2026-10-24T10:05:00Z", "claude-opus-5-5", usage.clone()),
            // The same message's next content block repeats its usage.
            assistant("m1", "r1", "s1", "2026-10-24T10:05:01Z", "claude-opus-5-5", usage.clone()),
            assistant("m2", "r2", "s1", "2026-10-24T10:55:00Z", "claude-opus-5-5", usage.clone()),
            assistant("m3", "r3", "s1", "2026-10-24T11:00:00Z", "<synthetic>", usage.clone()),
            assistant("m4", "r4", "s1", "2026-10-23T09:00:00Z", "claude-opus-5-5", usage.clone()),
            json!({ "type": "user", "timestamp": "2026-10-24T10:06:00Z", "message": { "role": "user", "content": "usage" } }).to_string(),
        ];
        std::fs::write(project.join("s1.jsonl"), lines.join("\n")).unwrap();
        // A resumed session copies m2 into its own transcript; a subagent's turn counts under its own id.
        let more = [
            assistant("m2", "r2", "s2", "2026-10-24T10:55:00Z", "claude-opus-5-5", usage.clone()),
            assistant("m5", "r5", "s2", "2026-10-24T10:30:00Z", "claude-haiku-5", json!({ "input_tokens": 10, "output_tokens": 20, "speed": "fast" })),
        ];
        std::fs::write(project.join("s2.jsonl"), more.join("\n")).unwrap();
        std::fs::write(project.join("s1/subagents/agent-a.jsonl"), assistant("m6", "r6", "s1", "2026-10-24T10:40:00Z", "claude-opus-5-5", usage.clone())).unwrap();

        let since = unix_of("2026-10-24T00:00:00Z").unwrap();
        let rows = read(&[dir.path().to_owned()], since, &table(), &PriceBook::default());
        let quarters: Vec<_> = rows.iter().map(|r| (r.at, r.model.as_str())).collect();
        let at = |iso| unix_of(iso).unwrap();
        assert_eq!(
            quarters,
            [(at("2026-10-24T10:00:00Z"), "claude-opus-5-5"), (at("2026-10-24T10:30:00Z"), "claude-haiku-5"), (at("2026-10-24T10:30:00Z"), "claude-opus-5-5"), (at("2026-10-24T10:45:00Z"), "claude-opus-5-5")]
        );
        let sum = |model: &str, f: fn(&Row) -> f64| rows.iter().filter(|r| r.model == model).map(f).sum::<f64>();
        let opus_tokens = [sum("claude-opus-5-5", |r| r.input as f64), sum("claude-opus-5-5", |r| r.cached as f64), sum("claude-opus-5-5", |r| r.cache_write as f64), sum("claude-opus-5-5", |r| r.output as f64)];
        assert_eq!(opus_tokens, [6.0, 3000.0, 300.0, 150.0], "m1 once, m2 once though resumed into s2, and the subagent's m6");
        let haiku = rows.iter().find(|r| r.model == "claude-haiku-5").unwrap();
        assert_eq!((haiku.speed, haiku.input, haiku.output), (Speed::Fast, 10, 20));
        let close = |a: f64, b: f64| (a - b).abs() < 1e-12;
        assert!(close(sum("claude-opus-5-5", |r| r.cost.unwrap().input), 6.0 * 5e-6));
        assert!(close(sum("claude-opus-5-5", |r| r.cost.unwrap().cache_read), 3000.0 * 0.5e-6));
        assert!(close(sum("claude-opus-5-5", |r| r.cost.unwrap().cache_write), 300.0 * 6.25e-6));
        assert!(close(sum("claude-opus-5-5", |r| r.cost.unwrap().output), 150.0 * 25e-6));
        assert!(close(sum("claude-opus-5-5", |r| r.savings), 3000.0 * 4.5e-6));
        let opus = rows.iter().find(|r| r.model == "claude-opus-5-5").unwrap();
        assert_ne!(haiku.session, opus.session);
        assert_eq!(haiku.premium, 0.0, "haiku has no fast tier, so fast is priced as standard");
    }

    #[test]
    fn each_row_carries_the_claude_session_id_of_its_lines_and_none_when_they_had_none() {
        let dir = tempfile::tempdir().unwrap();
        let usage = |input: u64| json!({ "input_tokens": input, "output_tokens": 1 });
        let lines = [
            assistant("m1", "r1", "s1", "2026-10-24T10:01:00Z", "claude-opus-5-5", usage(1)),
            assistant("m2", "r2", "s1", "2026-10-24T10:02:00Z", "claude-opus-5-5", usage(2)),
            assistant("m3", "r3", "s2", "2026-10-24T10:03:00Z", "claude-opus-5-5", usage(10)),
            json!({ "type": "assistant", "timestamp": "2026-10-24T10:04:00Z", "requestId": "r4", "message": { "id": "m4", "model": "claude-opus-5-5", "role": "assistant", "content": [], "usage": usage(100) } }).to_string(),
        ];
        std::fs::write(dir.path().join("s.jsonl"), lines.join("\n")).unwrap();
        let rows = read(&[dir.path().to_owned()], 0, &table(), &PriceBook::default());
        let ids: Vec<_> = rows.iter().map(|r| (r.at, r.input, r.session_id.as_str())).collect();
        let at = unix_of("2026-10-24T10:00:00Z").unwrap();
        assert_eq!(ids, [(at, 3, "s1"), (at, 10, "s2"), (at, 100, "")], "one quarter hour and model, a row per session, each named by its lines' id");
        let (s1, s2, none) = (&rows[0], &rows[1], &rows[2]);
        assert_ne!(s1.session, s2.session);
        assert_ne!(s1.session_id, s2.session_id);
        assert_eq!(serde_json::to_value(s1).unwrap()["session_id"], "s1");
        assert!(serde_json::to_value(none).unwrap().get("session_id").is_none(), "a row with no id sends no session_id");
    }

    #[test]
    fn prices_fast_mode_and_leaves_unknown_models_unpriced() {
        let rates = table();
        let priced = |model: &str, speed| {
            let mut row = Row { at: 0, model: model.into(), session: 0, session_id: String::new(), speed, input: 1_000_000, cached: 0, cache_write: 0, output: 0, cache_write_1h: 0, cost: None, premium: 0.0, savings: 0.0 };
            price(&mut row, &rates, &HashMap::from([("opus".to_owned(), Price { input: 2.0, output: 10.0, cache_read: None, cache_write: Some(4.0) })]));
            row
        };
        let fast = priced("claude-opus-5-5[1m]", Speed::Fast);
        assert_eq!(fast.cost.map(|c| c.input), Some(10.0));
        assert_eq!(fast.premium, 5.0);
        let set = priced("opus", Speed::Standard);
        assert_eq!(set.cost.map(|c| c.input), Some(2.0), "the user's price for a bare family name");
        for model in ["half-priced", "claude-unknown-1", "sonnet"] {
            assert_eq!(priced(model, Speed::Standard).cost, None, "{model}");
        }
        assert_eq!(lookup(&rates, "claude-haiku-5").map(|r| r.standard.cache_read), Some(1e-6), "an alias, with cache priced as input");
    }
    #[test]
    fn a_mapped_model_counts_and_prices_as_its_target() {
        let dir = tempfile::tempdir().unwrap();
        let usage = json!({ "input_tokens": 1_000_000, "output_tokens": 0 });
        let lines = [
            assistant("a", "ra", "s", "2026-10-24T10:05:00Z", "my-opus", usage.clone()),
            assistant("b", "rb", "s", "2026-10-24T10:06:00Z", "claude-opus-5-5", usage.clone()),
            assistant("c", "rc", "s", "2026-10-24T10:07:00Z", "loop-a", usage.clone()),
        ];
        std::fs::write(dir.path().join("s.jsonl"), lines.join("\n")).unwrap();
        let mut book = PriceBook::default();
        let aliases = HashMap::from([("my-opus".to_owned(), Some("alias-mid".to_owned())), ("alias-mid".to_owned(), Some("claude-opus-5-5".to_owned())), ("loop-a".to_owned(), Some("loop-b".to_owned())), ("loop-b".to_owned(), Some("loop-a".to_owned()))]);
        book.apply(HashMap::new(), aliases).unwrap();
        let rows = read(&[dir.path().to_owned()], 0, &table(), &book);
        let models: Vec<_> = rows.iter().map(|r| (r.model.as_str(), r.input, r.cost.map(|c| c.input))).collect();
        assert_eq!(models, [("claude-opus-5-5", 2_000_000, Some(10.0)), ("loop-a", 1_000_000, None)], "a chain resolves, a loop stays as it was");
        assert!(book.apply(HashMap::new(), HashMap::from([("x".to_owned(), Some(" x ".to_owned()))])).is_err());
        assert!(book.apply(HashMap::from([("x".to_owned(), Some(Price { input: -1.0, output: 0.0, cache_read: None, cache_write: None }))]), HashMap::new()).is_err());
        book.apply(HashMap::from([("y".to_owned(), Some(Price { input: 1.0, output: 2.0, cache_read: None, cache_write: None }))]), HashMap::from([("my-opus".to_owned(), None)])).unwrap();
        assert_eq!((book.prices.len(), book.aliases.contains_key("my-opus")), (1, false));
        let file = dir.path().join("prices.json");
        book.save(&file).unwrap();
        assert_eq!(PriceBook::load(Some(&file)), book);
    }

    #[test]
    fn limits_read_claudes_usage_answer_as_t3_code_does() {
        let init = json!({ "account": { "email": "me@example.com", "subscriptionType": "max", "tokenSource": "claude.ai" } });
        let usage = json!({ "rate_limits_available": true, "rate_limits": {
            "five_hour": { "utilization": 23.5, "resets_at": "2026-10-24T12:00:00Z" },
            "seven_day": { "utilization": 140, "resets_at": "2026-10-30T00:00:00Z" },
            "seven_day_opus": { "utilization": 10, "resets_at": null },
            "model_scoped": [{ "display_name": "Fable 5", "utilization": 40, "resets_at": "2026-10-30T00:00:00Z" }, { "display_name": "Unknown", "utilization": null, "resets_at": null }],
            "extra_usage": { "is_enabled": true, "monthly_limit": 5000, "used_credits": 1250, "utilization": 99 },
        } });
        let limits = limits_of(&init, &usage);
        assert_eq!((limits.email.as_deref(), limits.plan.as_deref(), limits.unavailable), (Some("me@example.com"), Some("Claude Max Subscription"), None));
        let windows: Vec<_> = limits.windows.iter().map(|w| (w.id.as_str(), w.kind, w.label.as_str(), w.used, w.minutes)).collect();
        assert_eq!(windows, [
            ("five_hour", "session", "Session", 23.5, Some(300)),
            ("seven_day", "weekly", "Weekly", 100.0, Some(10080)),
            ("seven_day_fable_5", "weekly", "Weekly · Fable 5", 40.0, Some(10080)),
            ("monthly_spend", "monthly", "Monthly spend", 25.0, None),
        ]);
        assert_eq!(limits.windows[0].resets_at, unix_of("2026-10-24T12:00:00Z"));
        let api = limits_of(&json!({ "account": { "tokenSource": "ANTHROPIC_API_KEY" } }), &json!({ "rate_limits_available": false, "rate_limits": null }));
        assert_eq!((api.plan.as_deref(), api.unavailable.as_deref()), (Some("Claude API Key"), Some("This account has no subscription limits.")));
        assert_eq!(plan_label("claude_team_subscription"), "Claude Team Subscription");
        assert_eq!(plan_label("business"), "Claude Business Subscription");
    }
}

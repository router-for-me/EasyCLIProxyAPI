import { Database } from 'bun:sqlite';
import { readFileSync } from 'node:fs';

const readSrc = (rel: string) => readFileSync(new URL(rel, import.meta.url), 'utf8');
const extractRawString = (src: string, anchor: string): string => {
  const start = src.indexOf(anchor);
  if (start < 0) throw new Error(`Missing anchor: ${anchor}`);
  const match = src.slice(start).match(/r#"([\s\S]*?)"#/);
  if (!match) throw new Error(`Missing raw string after: ${anchor}`);
  return match[1]!;
};

const usageSrc = readSrc('../src-tauri/crates/ecpa-usage/src/usage.rs');
const rollupsSrc = readSrc('../src-tauri/crates/ecpa-usage/src/usage/rollups.rs');
const database = new Database(':memory:');
database.exec('PRAGMA temp_store = MEMORY; PRAGMA cache_size = -16384;');
database.exec(extractRawString(usageSrc, 'fn initialize_usage_schema'));
database.exec('CREATE INDEX IF NOT EXISTS idx_usage_events_canceled_timestamp ON usage_events(canceled, timestamp_ms DESC);');
database.exec(extractRawString(rollupsSrc, 'ROLLUP_TABLES_AND_INDEXES_SQL'));
database.exec(extractRawString(rollupsSrc, 'ROLLUP_TRIGGERS_SQL'));

const DISPLAY_MODEL = "COALESCE(NULLIF(TRIM(alias), ''), NULLIF(TRIM(model), ''), 'unknown')";
const UPSTREAM = "CASE WHEN TRIM(auth_index) != '' THEN 'auth:' || TRIM(auth_index) ELSE 'provider:' || TRIM(provider) END";
const GROK47 = "(LOWER(TRIM(model)) = 'grok-4.7' OR LOWER(TRIM(model)) LIKE 'grok-4.7-%' OR LOWER(TRIM(model)) LIKE '%/grok-4.7' OR LOWER(TRIM(model)) LIKE '%/grok-4.7-%')";
const LONG_CTX = `input_tokens > 272000 OR (input_tokens > 200000 AND ${GROK47})`;
const LAT = 'failed = 0 AND canceled = 0 AND generate != 0 AND output_tokens > 0 AND latency_ms > 0';
const TTFT = 'failed = 0 AND canceled = 0 AND generate != 0 AND output_tokens > 0 AND ttft_ms IS NOT NULL AND ttft_ms > 0 AND latency_ms > ttft_ms AND latency_ms - ttft_ms >= 100';

const BASE_MS = 1_788_566_400_000;
const END_MS = BASE_MS + 1_000_000_000;
const RAW_WHERE = ` WHERE timestamp_ms >= ${BASE_MS} AND timestamp_ms <= ${END_MS}`;

const beforeQueries = [
  `SELECT COUNT(*), COALESCE(SUM(CASE WHEN failed=0 THEN 1 ELSE 0 END),0), COALESCE(SUM(CASE WHEN failed!=0 AND canceled=0 THEN 1 ELSE 0 END),0), COALESCE(SUM(CASE WHEN canceled!=0 THEN 1 ELSE 0 END),0),
    COALESCE(SUM(input_tokens),0), COALESCE(SUM(output_tokens),0), COALESCE(SUM(reasoning_tokens),0), COALESCE(SUM(cache_read_tokens),0), COALESCE(SUM(cache_creation_tokens),0), COALESCE(SUM(total_tokens),0), COALESCE(SUM(latency_ms),0),
    COALESCE(SUM(CASE WHEN ${LAT} THEN output_tokens END)*1000.0/NULLIF(SUM(CASE WHEN ${LAT} THEN latency_ms END),0),0.0), COALESCE(SUM(CASE WHEN ${LAT} THEN 1 ELSE 0 END),0), MIN(timestamp_ms), MAX(timestamp_ms)
   FROM usage_events${RAW_WHERE}`,
  `SELECT model, alias, service_tier, response_service_tier, executor_type, provider, auth_type, COUNT(*), COALESCE(SUM(input_tokens),0), COALESCE(SUM(output_tokens),0), COALESCE(SUM(cache_read_tokens),0), COALESCE(SUM(cache_creation_tokens),0),
    COALESCE(SUM(CASE WHEN (${LONG_CTX}) THEN input_tokens ELSE 0 END),0), COALESCE(SUM(CASE WHEN (${LONG_CTX}) THEN output_tokens ELSE 0 END),0), COALESCE(SUM(CASE WHEN (${LONG_CTX}) THEN cache_read_tokens ELSE 0 END),0), COALESCE(SUM(CASE WHEN (${LONG_CTX}) THEN cache_creation_tokens ELSE 0 END),0), COALESCE(SUM(total_tokens),0)
   FROM usage_events${RAW_WHERE} GROUP BY model, alias, service_tier, response_service_tier, executor_type, provider, auth_type`,
  `SELECT CASE WHEN timestamp_ms>0 THEN strftime('%Y-%m-%d-%H-', datetime(timestamp_ms/1000,'unixepoch','localtime')) || CASE WHEN CAST(strftime('%M', datetime(timestamp_ms/1000,'unixepoch','localtime')) AS INTEGER)<30 THEN '00' ELSE '30' END ELSE local_hour||'-00' END,
    ${DISPLAY_MODEL}, COUNT(*), COALESCE(SUM(CASE WHEN failed=0 THEN 1 ELSE 0 END),0), COALESCE(SUM(CASE WHEN failed!=0 AND canceled=0 THEN 1 ELSE 0 END),0), COALESCE(SUM(CASE WHEN canceled!=0 THEN 1 ELSE 0 END),0), COALESCE(SUM(total_tokens),0)
   FROM usage_events${RAW_WHERE} GROUP BY 1,2 ORDER BY 1 ASC, 2 ASC`,
  `SELECT ${DISPLAY_MODEL}, COALESCE(NULLIF(TRIM(provider),''),'Unknown Provider'), COALESCE(NULLIF(TRIM(source),''),'Unknown source'), COALESCE(NULLIF(TRIM(api_key_hash),''),'Unrecorded key'), MAX(TRIM(api_key_remark)), MAX(TRIM(api_key_display)),
    COUNT(*), COALESCE(SUM(CASE WHEN failed!=0 AND canceled=0 THEN 1 ELSE 0 END),0), COALESCE(SUM(total_tokens),0), TRIM(auth_index)
   FROM usage_events${RAW_WHERE} GROUP BY 1,2,3,4,10`,
  `SELECT ${UPSTREAM}, MAX(provider), MAX(source), MAX(TRIM(auth_index)), COUNT(*), SUM(CASE WHEN failed!=0 AND canceled=0 THEN 1 ELSE 0 END), SUM(total_tokens)
   FROM usage_events${RAW_WHERE} GROUP BY 1 ORDER BY 7 DESC, 1`,
].map((sql) => database.query(sql));

const sync30m = database.query(`
  INSERT INTO usage_rollups_30m (bucket_30m, fallback_hour, display_model, model, alias, provider, service_tier, response_service_tier, executor_type, auth_type, failed, canceled,
    requests, input_tokens, output_tokens, reasoning_tokens, cache_read_tokens, cache_creation_tokens, total_tokens, latency_ms_sum,
    tps_out_latency, tps_dur_latency, tps_cnt_latency, tps_out_ttft, tps_dur_ttft, tps_cnt_ttft,
    long_input_tokens, long_output_tokens, long_cache_read_tokens, long_cache_creation_tokens, min_ts, max_ts)
  SELECT CASE WHEN timestamp_ms>0 THEN timestamp_ms/1800000 ELSE -1 END, CASE WHEN timestamp_ms>0 THEN '' ELSE local_hour END,
    ${DISPLAY_MODEL}, model, alias, provider, service_tier, response_service_tier, executor_type, auth_type,
    CASE WHEN failed!=0 THEN 1 ELSE 0 END, CASE WHEN canceled!=0 THEN 1 ELSE 0 END,
    COUNT(*), COALESCE(SUM(input_tokens),0), COALESCE(SUM(output_tokens),0), COALESCE(SUM(reasoning_tokens),0),
    COALESCE(SUM(cache_read_tokens),0), COALESCE(SUM(cache_creation_tokens),0), COALESCE(SUM(total_tokens),0), COALESCE(SUM(latency_ms),0),
    COALESCE(SUM(CASE WHEN ${LAT} THEN output_tokens ELSE 0 END),0), COALESCE(SUM(CASE WHEN ${LAT} THEN latency_ms ELSE 0 END),0), COALESCE(SUM(CASE WHEN ${LAT} THEN 1 ELSE 0 END),0),
    COALESCE(SUM(CASE WHEN ${TTFT} THEN output_tokens ELSE 0 END),0), COALESCE(SUM(CASE WHEN ${TTFT} THEN latency_ms-ttft_ms ELSE 0 END),0), COALESCE(SUM(CASE WHEN ${TTFT} THEN 1 ELSE 0 END),0),
    COALESCE(SUM(CASE WHEN (${LONG_CTX}) THEN input_tokens ELSE 0 END),0), COALESCE(SUM(CASE WHEN (${LONG_CTX}) THEN output_tokens ELSE 0 END),0),
    COALESCE(SUM(CASE WHEN (${LONG_CTX}) THEN cache_read_tokens ELSE 0 END),0), COALESCE(SUM(CASE WHEN (${LONG_CTX}) THEN cache_creation_tokens ELSE 0 END),0),
    MIN(timestamp_ms), MAX(timestamp_ms)
  FROM usage_events WHERE id > ?1 AND id <= ?2 GROUP BY 1,2,3,4,5,6,7,8,9,10,11,12
  ON CONFLICT(bucket_30m, fallback_hour, display_model, model, alias, provider, service_tier, response_service_tier, executor_type, auth_type, failed, canceled) DO UPDATE SET
    requests=usage_rollups_30m.requests+excluded.requests, input_tokens=usage_rollups_30m.input_tokens+excluded.input_tokens,
    output_tokens=usage_rollups_30m.output_tokens+excluded.output_tokens, reasoning_tokens=usage_rollups_30m.reasoning_tokens+excluded.reasoning_tokens,
    cache_read_tokens=usage_rollups_30m.cache_read_tokens+excluded.cache_read_tokens, cache_creation_tokens=usage_rollups_30m.cache_creation_tokens+excluded.cache_creation_tokens,
    total_tokens=usage_rollups_30m.total_tokens+excluded.total_tokens, latency_ms_sum=usage_rollups_30m.latency_ms_sum+excluded.latency_ms_sum,
    tps_out_latency=usage_rollups_30m.tps_out_latency+excluded.tps_out_latency, tps_dur_latency=usage_rollups_30m.tps_dur_latency+excluded.tps_dur_latency, tps_cnt_latency=usage_rollups_30m.tps_cnt_latency+excluded.tps_cnt_latency,
    tps_out_ttft=usage_rollups_30m.tps_out_ttft+excluded.tps_out_ttft, tps_dur_ttft=usage_rollups_30m.tps_dur_ttft+excluded.tps_dur_ttft, tps_cnt_ttft=usage_rollups_30m.tps_cnt_ttft+excluded.tps_cnt_ttft,
    long_input_tokens=usage_rollups_30m.long_input_tokens+excluded.long_input_tokens, long_output_tokens=usage_rollups_30m.long_output_tokens+excluded.long_output_tokens,
    long_cache_read_tokens=usage_rollups_30m.long_cache_read_tokens+excluded.long_cache_read_tokens, long_cache_creation_tokens=usage_rollups_30m.long_cache_creation_tokens+excluded.long_cache_creation_tokens,
    min_ts=MIN(usage_rollups_30m.min_ts,excluded.min_ts), max_ts=MAX(usage_rollups_30m.max_ts,excluded.max_ts)`);

const syncAnalysis = [
  [0, DISPLAY_MODEL, "''", "''", "''", "''"],
  [1, "COALESCE(NULLIF(TRIM(provider),''),'Unknown Provider')", "''", "''", "''", "''"],
  [2, 'TRIM(source)', 'provider', 'TRIM(auth_index)', 'MAX(source)', "''"],
  [3, "COALESCE(NULLIF(TRIM(api_key_hash),''),'Unrecorded key')", "''", "''", 'MAX(TRIM(api_key_remark))', 'MAX(TRIM(api_key_display))'],
].map(([dim, k1, k2, k3, e1, e2]) => database.query(`
  INSERT INTO usage_rollups_analysis (bucket_hour, dim, k1, k2, k3, failed, canceled, requests, tokens, extra1, extra2)
  SELECT CASE WHEN timestamp_ms>0 THEN timestamp_ms/21600000 ELSE -1 END, ${dim}, ${k1}, ${k2}, ${k3},
    CASE WHEN failed!=0 THEN 1 ELSE 0 END, CASE WHEN canceled!=0 THEN 1 ELSE 0 END, COUNT(*), COALESCE(SUM(total_tokens),0), ${e1}, ${e2}
  FROM usage_events WHERE id > ?1 AND id <= ?2 GROUP BY 1,3,4,5,6,7
  ON CONFLICT(bucket_hour, dim, k1, k2, k3, failed, canceled) DO UPDATE SET
    requests=usage_rollups_analysis.requests+excluded.requests, tokens=usage_rollups_analysis.tokens+excluded.tokens,
    extra1=MAX(usage_rollups_analysis.extra1,excluded.extra1), extra2=MAX(usage_rollups_analysis.extra2,excluded.extra2)`));

const afterQueries = [
  database.query(`SELECT * FROM usage_rollups_30m WHERE bucket_30m >= ${Math.floor(BASE_MS / 1_800_000)} AND bucket_30m <= ${Math.floor(END_MS / 1_800_000)}`),
  database.query(`SELECT dim, k1, k2, k3, failed, canceled, SUM(requests), SUM(tokens), MAX(extra1), MAX(extra2) FROM usage_rollups_analysis WHERE bucket_hour >= ${Math.floor(BASE_MS / 21_600_000)} AND bucket_hour <= ${Math.floor(END_MS / 21_600_000)} GROUP BY dim, k1, k2, k3, failed, canceled`),
];

const medianMs = (queries: ReturnType<Database['query']>[]) =>
  Number(Array.from({ length: 4 }, () => { const t = performance.now(); for (const q of queries) q.all(); return performance.now() - t; }).slice(1).sort((a, b) => a - b)[1]!.toFixed(2));

const insert = database.query('INSERT INTO usage_events(event_key,timestamp,timestamp_ms,local_hour,model,provider,source,auth_index,api_key_hash,latency_ms,ttft_ms,input_tokens,output_tokens,total_tokens,created_at) VALUES (?,?,?,?,?,?,?,?,?,3000,1000,1000,200,1200,?)');
const ts = '2026-09-05T00:00:00Z';
let inserted = 0, syncedId = 0;

console.log('Synthetic in-memory SQLite (7-day span); repo schema/indexes/rollups; before = 5 raw dashboard queries, after = 2 rollup queries.');
for (const size of [10_000, 100_000, 300_000]) {
  database.transaction(() => {
    while (inserted < size) {
      inserted += 1;
      insert.run(`event-${inserted}`, ts, BASE_MS + inserted * 2_000, `2026-09-05-${inserted % 24}`, `model-${inserted % 10}`, `provider-${inserted % 5}`, `source-${inserted % 25}`, `auth-${inserted % 15}`, `key-${inserted % 15}`, ts);
    }
    sync30m.run(syncedId, inserted);
    for (const s of syncAnalysis) s.run(syncedId, inserted);
    syncedId = inserted;
  })();
  const beforeMs = medianMs(beforeQueries);
  const afterMs = medianMs(afterQueries);
  console.log(JSON.stringify({ records: size, before: { queries: beforeQueries.length, medianMs: beforeMs }, after: { queries: afterQueries.length, medianMs: afterMs }, speedupX: Number((beforeMs / Math.max(afterMs, 0.01)).toFixed(1)) }));
}
database.close();

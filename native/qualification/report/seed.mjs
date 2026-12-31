import { readFileSync } from "node:fs";

export const comparison = JSON.parse(readFileSync(new URL("comparison.json", import.meta.url)));

const standardModels = [
  "gpt-5.4", "gpt-5.4-mini", "gpt-5.4-nano", "gpt-5.3-codex", "gpt-5.2",
  "gpt-6.1-sol", "gpt-6.2-sol", "gpt-6.3-astra", "unknown", "future<&>",
  "codex-auto-review", "gpt-5.5", "gpt-5.1-codex-mini",
];
const standardNames = ["Alpha & Co", "Beta <demo>", "Tiny", "Unknown", "Review", "Micro"];
const standardKeys = ["a", "b", "tiny", "future", "review", "micro"];
const stamp = ms => new Date(ms).toISOString().replace("Z", "000+00:00");

export function seed(db, scenario) {
  db.exec(`
    DELETE FROM credit_observations;
    DELETE FROM quota_reads;
    UPDATE ledger_meta SET value='73' WHERE key='ledger_revision';
    UPDATE capture_runs SET started_at='2026-12-14T10:00:00+00:00',
      completed_at='2026-12-14T10:01:00+00:00',ledger_revision=73;
  `);
  if (scenario === "empty") return;
  const ranking = scenario === "ranking";
  const models = ranking ? [...new Set(comparison.events.map(e => e[1]))] : standardModels;
  const keys = ranking ? [...new Set(comparison.events.map(e => e[0]))].reverse() : standardKeys;
  const names = ranking ? keys : standardNames;
  for (const [i, name] of models.entries()) {
    db.prepare("INSERT INTO ledger_models VALUES(?,?)").run(i + 1, name);
  }
  for (const [i, key] of keys.entries()) {
    const id = i + 1;
    db.prepare("INSERT INTO ledger_projects VALUES(?,?,?,'[]','')").run(id, key, names[i]);
    db.prepare("INSERT INTO ledger_contexts VALUES(?,?,?,'','','','high','','[]')").run(id, key, id);
    for (const role of ["root", "subagent"]) {
      const task = key + role;
      db.prepare("INSERT INTO ledger_tasks VALUES(?,?,?,?,?,'','','')")
        .run(task, role === "root" ? "" : key + "root", role, task, id);
    }
    db.prepare("INSERT INTO ledger_sources VALUES(?,?,?,'dir','active','1',?,4096,1,'',null,0,0,'','')")
      .run(id, key, "synthetic-" + key, key);
    db.prepare("INSERT INTO ledger_generations VALUES(?,?,?,1,'trusted',4096,1,'','',100,'','')")
      .run(id, id, key);
  }
  let id = 0;
  const insert = db.prepare("INSERT INTO ledger_usage_events VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)");
  function event(at, project, model, input, output = 0, cached = 0, sub = false) {
    const key = keys[project - 1];
    const role = sub ? "subagent" : "root";
    insert.run(++id, project, id, stamp(at), at * 1000, key + role, "turn" + id, model, project,
      sub ? key + "root" : "", role, input, cached, 0, output, Math.floor(output / 3), input + output);
  }
  if (ranking) {
    const start = Date.parse(comparison.date + "T12:00Z");
    for (const [key, model, input, cached, output, role] of comparison.events) {
      event(start + id * 1000, keys.indexOf(key) + 1, models.indexOf(model) + 1,
        input, output, cached, role === "subagent");
    }
    return;
  }
  for (const [start, hours] of [["2026-03-08T05:00Z", 23], ["2026-11-01T04:00Z", 25]]) {
    const ms = Date.parse(start);
    event(ms - 1, 1, 1, 777777);
    for (let h = 0; h < hours; ++h) {
      event(ms + h * 3600000, 1 + h % 2, 1 + h % models.length, 1200 + h, 300 + h, 600, h % 3 === 1);
    }
    event(ms + hours * 3600000 - 1, 1, 1, 17);
    event(ms + hours * 3600000, 1, 1, 888888);
  }
  const base = Date.parse("2026-09-01T14:32Z");
  for (let d = 0; d < 104; d++) {
    if (d === 61 || d % 11 === 0) continue;
    event(base + d * 86400000, 1 + d % 2, 1 + d % models.length, 272000 + d % 2, 8096 + d, 49000, d % 3 === 0);
  }
  const fold = Date.parse("2026-11-01T05:30Z");
  event(fold, 3, 1, 1);
  event(fold, 4, 10, 867, 35);
  event(fold, 5, 11, 314, 159);
  event(fold, 6, 1, 1, 0, 1);
  // Missing turn IDs and repeated models on one turn change the cost denominators.
  db.exec(`
    UPDATE ledger_usage_events SET turn_id='' WHERE timestamp LIKE '2026-10-1%';
    UPDATE ledger_usage_events SET turn_id='shared' WHERE timestamp LIKE '2026-11-01%'
      AND context_id=2 AND usage_role='root';
  `);
  if (scenario === "partial") {
    db.exec(`
      UPDATE ledger_sources SET is_stale=1, size_bytes=5000,
        stale_reason='paginated_history_opening_counter_unavailable' WHERE source_id=2;
      UPDATE capture_runs SET outcome='failed',error='synthetic failure';
      UPDATE ledger_meta SET value='{"status":"partial","artifacts_total":7,
        "tasks_total":5,"completed":["a"],"unavailable":{"b":"missing"}}'
        WHERE key='image_backfill_state_v1';
    `);
  }
  if (scenario === "weekly") {
    db.exec("UPDATE ledger_usage_events SET model_id=1 WHERE timestamp < '2026-10-01'");
    quota(db, false);
  }
  if (scenario === "history" || scenario === "partial") {
    quota(db, true);
    for (let day = -6; day < 9; day++) {
      for (let i = 0; i < 12; i++) event(fold + day * 86400000 + i * 600000, 1, 1, 1000, 600, 500);
    }
    signals(db);
  }
  db.exec(`UPDATE ledger_generations SET record_count=(SELECT count(*) FROM
    ledger_usage_events e WHERE e.generation_id=ledger_generations.generation_id)`);
}

function quota(db, primary) {
  const read = db.prepare("INSERT INTO quota_reads VALUES(?,null,?,'pro',?,'')");
  const credit = db.prepare("INSERT INTO credit_observations VALUES(?,?,1,0,'')");
  const observation = db.prepare(`INSERT INTO quota_observations
    VALUES(?,?,?,1,'codex',?,'pro',?,?,?,?,null)`);
  const source = db.prepare("INSERT INTO quota_provenance VALUES(?,?,'live')");
  const week = 7 * 86400000;
  const start = Date.parse("2026-09-01T00:00Z");
  let n = 0;
  for (let w = 0; w < 15; w++) {
    const count = w === 14 ? 112 : 14;
    for (let i = 0; i < count; i++) {
      const ms = start + w * week + i * week / count + 1800000;
      const at = stamp(ms);
      read.run(++n, at, n * 320000);
      credit.run(n, (9000 - n * 1.125).toFixed(3));
      const point = (slot, used, duration, reset) => {
        const key = slot + n;
        observation.run(key, at, at, slot, used, duration, reset / 1000, 1200);
        source.run(key, "read:" + n);
      };
      point("secondary", Math.floor(i * 95 / count) + 1, 10080, start + (w + 1) * week);
      const five = 5 * 3600000;
      if (primary) point("primary", Math.floor(ms % five * 75 / five), 300, (Math.floor(ms / five) + 1) * five);
    }
  }
}

function signals(db) {
  db.exec(`
    UPDATE ledger_meta SET value='9' WHERE key='speed_revision';
    INSERT INTO speed_recovery(generation_id,target_offset,status,reason)
      VALUES(1,4096,'complete',''),(2,0,'unmeasurable','missing_source');
    INSERT INTO ledger_speed_facts
      SELECT generation_id,source_record_index,'resp'||event_id,timestamp_us,
        json_object('usage',json_array(1000,500,0,600,200,1600),'min_item_ms',10,
        'metric_version',1,'start_ms',0,'end_ms',event_id*10),'sig',''
      FROM ledger_usage_events WHERE output_tokens=600;
    INSERT INTO ledger_speed_identities
      SELECT response_id,generation_id,record_index,0 FROM ledger_speed_facts;
    WITH images(id,model,project) AS (VALUES
      (1,'gpt-image-2',1),(2,'gpt-image-2.5-sunburst-2026-09-12',2),(3,'future-image',1))
    INSERT INTO ledger_image_events
      SELECT id,project,'call'||id,'2026-11-01T06:00:00+00:00',unixepoch('2026-11-01T06:00:00Z')*1000000,
        project_key||'root',project_key||'root','root','image-turn',project,
        CASE id WHEN 1 THEN 'generate' WHEN 2 THEN 'edit_reference' ELSE 'unknown' END,
        CASE id WHEN 1 THEN 'succeeded' WHEN 2 THEN 'failed' ELSE 'attempted' END,
        CASE id WHEN 1 THEN 2 ELSE 0 END,null,null,'','','','','',
        json_array(json_object('source','response_usage','confidence','exact','raw_identity',model)),
        '{"text_input_tokens":100,"cached_text_input_tokens":5,"text_output_tokens":10,
          "image_input_tokens":20,"cached_image_input_tokens":30,"image_output_tokens":1000}'
      FROM images JOIN ledger_projects ON project=project_id;
  `);
}

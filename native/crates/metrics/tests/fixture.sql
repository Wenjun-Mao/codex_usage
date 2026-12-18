INSERT INTO ledger_sources VALUES
 (1,'s','synthetic','dir','active','1','2',100,1,'date',null,1,0,'',''),
 (2,'b','synthetic2','dir','active','2','2',100,1,'date',null,0,0,'',''),
 (3,'c','synthetic3','dir','active','3','2',100,1,'date',null,0,0,'','');
INSERT INTO ledger_generations VALUES
 (1,1,'g',1,'trusted',100,1,'h','b',1,'a','b'),
 (2,2,'b',1,'trusted',100,1,'h','b',1,'a','b'),
 (3,3,'c',1,'trusted',100,1,'h','b',1,'a','b'),
 (4,1,'old',0,'superseded',100,1,'h','b',1,'a','b');
INSERT INTO ledger_projects VALUES (1,'a','A&B <script>','[]',''),(2,'b','Beta','[]','');
INSERT INTO ledger_tasks VALUES ('t','','root','t',1,'','a','b'),('u','','root','u',2,'','a','b');
INSERT INTO ledger_contexts VALUES (1,'context',1,'','','','','','["alias"]'),(2,'other',2,'','','','','','[]');
INSERT INTO ledger_models VALUES (1,'gpt-6.2-sol'),(2,'Test <script>');
UPDATE ledger_meta SET value='9' WHERE key='speed_revision';
INSERT INTO speed_recovery(generation_id,target_offset,status,reason) VALUES
 (1,100,'complete',''),(3,0,'unmeasurable','missing_source'),(4,0,'complete','');
INSERT INTO ledger_transitions VALUES
 (1,'t','a','Old','new','New','2026-11-01T06:00:00+00:00',100,'[]','["t"]');

-- Distinct buckets on both sides of the Toronto fold, a gap, and one
-- threshold miss. Different sample counts make pooled medians observable.
WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM seq WHERE i<20),
 samples(id,at_time,n,model,generation) AS (VALUES
 (1,'2026-10-28T12:00:00+00:00',20,1,1),
 (2,'2026-11-01T05:20:00+00:00',6,1,1),
 (3,'2026-11-01T06:30:00+00:00',5,1,1),
 (4,'2026-11-01T08:30:00+00:00',4,1,1),
 (5,'2026-11-02T00:00:00+00:00',5,2,2),
 (6,'2026-11-02T12:00:00+00:00',7,1,1),
 (7,'2026-11-03T12:00:00+00:00',9,1,4))
INSERT INTO ledger_usage_events
SELECT id*100+i,generation,id*100+i,at_time,unixepoch(at_time)*1000000,
 case when generation=2 then 'u' else 't' end,'turn',model,model,'','root',0,0,0,600,100,600
FROM seq CROSS JOIN samples WHERE i<=n;
INSERT INTO ledger_speed_facts
SELECT generation_id,source_record_index,'response'||event_id,timestamp_us,
 json_object('usage',json_array(0,0,0,600,100,600),'min_item_ms',10,'metric_version',1,
 'start_ms',0,'end_ms',event_id*10),'sig','' FROM ledger_usage_events;
INSERT INTO ledger_speed_identities
SELECT response_id,generation_id,record_index,0 FROM ledger_speed_facts;

WITH images(id,model,project,generation) AS (VALUES
 (1,'gpt-image-2',1,1),(2,'gpt-image-2.5-sunburst-2026-09-12',2,2),
 (3,'gpt-image-2.6-future',1,1),(4,'gpt-image-2',1,4))
INSERT INTO ledger_image_events
SELECT id,generation,'call'||id,'2026-11-01T06:00:00+00:00',unixepoch('2026-11-01T06:00:00Z')*1000000,
 't','t','root','turn',project,case id when 1 then 'generate' when 2 then 'edit_reference' else 'unknown' end,
 case id when 1 then 'succeeded' when 2 then 'failed' else 'attempted' end,
 case id when 1 then 2 else 0 end,null,null,'','','','','',
 json_array(json_object('source','response_usage','confidence','exact','raw_identity',model)),
 '{"text_input_tokens":100,"cached_text_input_tokens":5,"text_output_tokens":10,"image_input_tokens":20,"cached_image_input_tokens":30,"image_output_tokens":1000}'
FROM images;

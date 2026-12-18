-- Only synthetic rows; the referenced rollout does not exist.
insert into ledger_sources values
 (1,'SECRET_SOURCE','/SECRET/rollout.jsonl','/SECRET','active','','',99,0,'',null,0,0,'','SECRET_ERROR');
insert into ledger_generations values
 (1,1,'SECRET_KEY',1,'trusted',99,0,'','',3,'',''),
 (2,1,'SECRET_OTHER',2,'staging',99,0,'','',1,'','');
insert into ledger_projects values
 (1,'/SECRET/A','SECRET_PROJECT_A','[]',''),
 (2,'/SECRET/B','SECRET_PROJECT_B','[]','');
insert into ledger_tasks values
 ('SECRET_AGENT','','root','SECRET_TITLE',1,'/SECRET/A','',''),
 ('SECRET_CHILD','SECRET_AGENT','subagent','SECRET_TITLE',1,'/SECRET/A','',''),
 ('SECRET_OTHER','','root','SECRET_TITLE',2,'/SECRET/B','','');
insert into ledger_contexts values
 (1,'SECRET_CONTEXT',1,'/SECRET/A','','','','','[]'),
 (2,'SECRET_CONTEXT_B',2,'/SECRET/B','','','','','[]');
insert into ledger_models values (1,'gpt-6-sol'),(2,'/SECRET/unsafe model');
insert into ledger_usage_events values
 (1,1,1,'2026-10-05T16:00:00Z',unixepoch('2026-10-05T16:00:00Z')*1000000,'SECRET_AGENT','turn',1,1,'','root',990,500,10,10,3,1000),
 (2,1,2,'2026-10-06T16:00:00Z',unixepoch('2026-10-06T16:00:00Z')*1000000,'SECRET_OTHER','turn',1,2,'','root',1990,500,0,10,10,2000),
 (3,1,3,'2026-10-05T17:00:00Z',unixepoch('2026-10-05T17:00:00Z')*1000000,'SECRET_CHILD','turn',2,1,'SECRET_AGENT','subagent',80,20,10,20,10,100),
 (4,2,1,'2026-10-06T16:00:00Z',unixepoch('2026-10-06T16:00:00Z')*1000000,'SECRET_AGENT','other',1,1,'','root',9999,0,0,0,0,9999);
insert into ledger_image_events values
 (1,1,'SECRET_CALL','2026-10-06T16:00:00Z',unixepoch('2026-10-06T16:00:00Z')*1000000,
 'SECRET_OTHER','SECRET_OTHER','root','turn',2,'generate','succeeded',1,1024,1024,'png','auto','gpt-image','2','gpt-image-2',
 '[{"source":"response_usage","raw_identity":"gpt-image-2","confidence":"exact","version":"2"}]',
 '{"text_input_tokens":100,"cached_text_input_tokens":0,"image_input_tokens":20,"cached_image_input_tokens":0,"image_output_tokens":500,"text_output_tokens":0}');
insert into capture_runs(run_id,request_kind,started_at,completed_at,outcome,ledger_revision,stats_json,error) values
 (1,'manual','2026-10-06T16:30:00Z','2026-10-06T16:30:01Z','failed',1,'{}','SECRET_FAILURE');
insert into quota_reads values (1,1,'2026-10-06T16:30:00Z','pro',99000,'SECRET_PROBE');
insert into quota_observations values ('SECRET_OBS','2026-10-06T16:30:00Z','2026-10-06T16:30:00Z',1,
 'codex','primary','pro',12.5,300,unixepoch('2026-10-06T19:00:00Z'),null,null);
insert into quota_provenance values ('SECRET_OBS','read:1','live');
insert into credit_observations values (1,'123.45',1,0,'');

CREATE TABLE ledger_audio_events (
    generation_id INTEGER NOT NULL REFERENCES ledger_generations(generation_id) ON DELETE CASCADE,
    call_hash TEXT NOT NULL CHECK (length(call_hash)=64 AND length(CAST(call_hash AS BLOB))=64 AND call_hash NOT GLOB '*[^0-9a-f]*'),
    owner_hash TEXT NOT NULL CHECK (length(owner_hash)=64 AND length(CAST(owner_hash AS BLOB))=64 AND owner_hash NOT GLOB '*[^0-9a-f]*'),
    receipt_hash TEXT NOT NULL CHECK (receipt_hash='' OR (length(receipt_hash)=64 AND length(CAST(receipt_hash AS BLOB))=64 AND receipt_hash NOT GLOB '*[^0-9a-f]*')),
    timestamp_us INTEGER NOT NULL CHECK (timestamp_us>0),
    project_id INTEGER NOT NULL REFERENCES ledger_projects(project_id),
    kind TEXT NOT NULL CHECK (kind IN ('generate','extend','lookup')),
    outcome TEXT NOT NULL CHECK (outcome IN ('succeeded','attempted','failed','unverified')),
    requested_ms INTEGER CHECK (requested_ms BETWEEN 100 AND 180000 AND requested_ms%100=0),
    elapsed_ms INTEGER CHECK (elapsed_ms>=0),
    wav_bytes INTEGER CHECK (wav_bytes>0),
    allow_estimate INTEGER NOT NULL CHECK (allow_estimate IN (0,1)),
    CHECK (outcome!='succeeded' OR (receipt_hash!='' AND wav_bytes IS NOT NULL)),
    PRIMARY KEY (generation_id,call_hash)
) STRICT, WITHOUT ROWID;

/// Shared by local reports and fleet export. One extension receipt can be
/// replayed in different pages, or after its wrapper already settled. Pick
/// a canonical receipt *before* applying date/project filters. Legacy rows
/// have no item identity and are independent, even within the same turn.
pub const TRUSTED_IMAGES: &str = "
    WITH candidates AS (
        SELECT image_event_id, task_id, timestamp_us, outcome,
               json_extract(nullif(usage_json,''),'$.image_item_hash') AS item,
               json_extract(nullif(usage_json,''),'$.reference_count') IS NOT NULL AS placements,
               (SELECT count(*) FROM json_each(nullif(usage_json,''))
                WHERE type!='null' AND key NOT IN ('image_item_hash','reference_count')) AS counters
        FROM ledger_image_events JOIN ledger_generations USING(generation_id)
        WHERE status='trusted'
    ), ranked AS (
        SELECT image_event_id, row_number() OVER (
            PARTITION BY task_id, coalesce(item, image_event_id)
            ORDER BY counters DESC, outcome='succeeded' DESC, placements DESC,
                     timestamp_us, image_event_id
        ) AS occurrence
        FROM candidates
    )
    SELECT e.* FROM ranked JOIN ledger_image_events e USING(image_event_id)
    WHERE occurrence=1";

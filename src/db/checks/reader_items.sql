select exists(select 1 from reader_items
where
    typeof(id) <> 'text' or typeof(title) <> 'text' or typeof(source_type) <> 'text' or
    typeof(source_hash) <> 'text' or typeof(status) <> 'text' or typeof(voice) <> 'text' or
    typeof(tts_backend) <> 'text' or typeof(storage_dir) <> 'text' or
    typeof(source_path) <> 'text' or typeof(normalized_text_path) <> 'text' or
    typeof(manifest_path) <> 'text' or typeof(extractor_version) <> 'text' or
    typeof(quality_warnings) <> 'text' or
    typeof(source_url) not in ('null','text') or typeof(author) not in ('null','text') or
    typeof(published_at) not in ('null','text') or typeof(notes) not in ('null','text') or
    typeof(uploaded_at) not in ('integer','real') or uploaded_at < 0 or uploaded_at > :timestamp or
    (generated_at is not null and (typeof(generated_at) not in ('integer','real') or generated_at < 0 or generated_at > :timestamp)) or
    (tts_speed is not null and (typeof(tts_speed) not in ('integer','real') or tts_speed <= 0 or tts_speed > 10)) or
    typeof(total_duration) not in ('integer','real') or total_duration < 0 or total_duration > 1e9 or
    typeof(segment_count) <> 'integer' or segment_count < 0 or segment_count > :item_segments or
    typeof(audio_bytes) <> 'integer' or
    (quality_score is not null and (typeof(quality_score) not in ('integer','real') or abs(quality_score) > 1e6)) or
    (cleanup_after is not null and (typeof(cleanup_after) not in ('integer','real') or cleanup_after < 0 or cleanup_after > :timestamp)) or
    length(cast(id as blob)) > :route_id or length(cast(title as blob)) > :field_bytes or
    length(cast(coalesce(source_url,'') as blob)) > :field_bytes or
    length(cast(source_type as blob)) > :field_bytes or length(cast(source_hash as blob)) > :field_bytes or
    length(cast(coalesce(author,'') as blob)) > :field_bytes or
    length(cast(coalesce(published_at,'') as blob)) > :field_bytes or length(cast(status as blob)) > :field_bytes or
    length(cast(voice as blob)) > :field_bytes or length(cast(tts_backend as blob)) > :field_bytes or
    length(cast(storage_dir as blob)) > :field_bytes or length(cast(source_path as blob)) > :field_bytes or
    length(cast(normalized_text_path as blob)) > :field_bytes or length(cast(manifest_path as blob)) > :field_bytes or
    length(cast(extractor_version as blob)) > :field_bytes or length(cast(quality_warnings as blob)) > :field_bytes or
    length(cast(coalesce(notes,'') as blob)) > :text_bytes or
    instr(id,char(0)) > 0 or instr(title,char(0)) > 0 or
    instr(coalesce(source_url,''),char(0)) > 0 or instr(source_type,char(0)) > 0 or
    instr(source_hash,char(0)) > 0 or instr(coalesce(author,''),char(0)) > 0 or
    instr(coalesce(published_at,''),char(0)) > 0 or instr(status,char(0)) > 0 or
    instr(voice,char(0)) > 0 or instr(tts_backend,char(0)) > 0 or
    instr(storage_dir,char(0)) > 0 or instr(source_path,char(0)) > 0 or
    instr(normalized_text_path,char(0)) > 0 or instr(manifest_path,char(0)) > 0 or
    instr(extractor_version,char(0)) > 0 or instr(quality_warnings,char(0)) > 0 or
    instr(coalesce(notes,''),char(0)) > 0 or audio_bytes < 0 or audio_bytes > :audio_bytes * :item_segments)

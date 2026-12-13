select exists(select 1 from reader_segments
where
    typeof(id) <> 'integer' or typeof(segment_index) <> 'integer' or
    segment_index < 0 or segment_index >= :item_segments or
    typeof(item_id) <> 'text' or typeof(heading_path) <> 'text' or typeof(kind) <> 'text' or
    typeof(text) <> 'text' or typeof(status) <> 'text' or
    typeof(coalesce(audio_path,'')) <> 'text' or typeof(audio_sha256) <> 'text' or
    typeof(char_start) <> 'integer' or typeof(char_end) <> 'integer' or
    char_start < 0 or char_end < char_start or char_end > 1e9 or
    typeof(duration) not in ('integer','real') or duration < 0 or duration > 1e9 or
    typeof(audio_bytes) <> 'integer' or
    length(cast(item_id as blob)) > :route_id or length(cast(heading_path as blob)) > :field_bytes or
    length(cast(kind as blob)) > :field_bytes or length(cast(text as blob)) > :text_bytes or
    length(cast(coalesce(audio_path,'') as blob)) > :field_bytes or length(cast(status as blob)) > :field_bytes or
    length(cast(audio_sha256 as blob)) > :field_bytes or
    instr(item_id,char(0)) > 0 or instr(heading_path,char(0)) > 0 or
    instr(kind,char(0)) > 0 or instr(text,char(0)) > 0 or
    instr(coalesce(audio_path,''),char(0)) > 0 or instr(status,char(0)) > 0 or
    instr(audio_sha256,char(0)) > 0 or
    audio_bytes < 0 or audio_bytes > :audio_bytes)

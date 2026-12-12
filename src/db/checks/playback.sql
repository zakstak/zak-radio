select
    exists(select 1 from reader_playback where
        typeof(item_id) <> 'text' or length(cast(item_id as blob)) > :route_id or instr(item_id,char(0)) > 0 or
        typeof(segment_index) <> 'integer' or segment_index < 0 or segment_index >= :item_segments or
        typeof(position) not in ('integer','real') or position < 0 or position > 1e9 or
        typeof(playing) <> 'integer' or playing not in (0,1) or
        typeof(updated_at) not in ('integer','real') or updated_at < 0 or updated_at > :timestamp or
        typeof(revision) <> 'integer' or revision < 0 or revision >= :revision_limit or
        typeof(writer_id) <> 'text' or length(cast(writer_id as blob)) > 128 or instr(writer_id,char(0)) > 0 or
        typeof(writer_sequence) <> 'integer' or writer_sequence < 0) or
    exists(select 1 from stations where
        typeof(id) <> 'text' or length(cast(id as blob)) > 64 or instr(id,char(0)) > 0 or typeof(kind) <> 'text' or
        typeof(owner_hash) <> 'text' or length(cast(owner_hash as blob)) > 64 or instr(owner_hash,char(0)) > 0 or
        (kind = 'temporary' and (length(cast(owner_hash as blob)) <> 64 or owner_hash glob '*[^0-9a-f]*')) or
        typeof(creator_bucket) <> 'text' or length(cast(creator_bucket as blob)) > 64 or instr(creator_bucket,char(0)) > 0 or
        (kind = 'shared' and creator_bucket <> '') or
        (kind = 'temporary' and
         (length(cast(creator_bucket as blob)) <> 64 or creator_bucket glob '*[^0-9a-f]*')) or
        typeof(track_id) <> 'text' or length(cast(track_id as blob)) > :route_id or instr(track_id,char(0)) > 0 or
        typeof(position) not in ('integer','real') or position < 0 or position > 1e9 or
        typeof(playing) <> 'integer' or playing not in (0,1) or
        typeof(repeat_one) <> 'integer' or repeat_one not in (0,1) or
        typeof(shuffle) <> 'integer' or shuffle not in (0,1) or
        typeof(created_at) not in ('integer','real') or created_at < 0 or created_at > :timestamp or
        typeof(updated_at) not in ('integer','real') or updated_at < 0 or updated_at > :timestamp or
        typeof(track_changed_at) not in ('integer','real') or track_changed_at < 0 or track_changed_at > :timestamp or
        (expires_at is not null and (typeof(expires_at) not in ('integer','real') or expires_at < 0 or expires_at > :timestamp)) or
        typeof(revision) <> 'integer' or revision < 1 or revision >= :revision_limit) or
    ((select count(*) from stations) > :temporary + 1) or
    exists(select 1 from station_creation_keys where
        typeof(key_hash) <> 'text' or length(cast(key_hash as blob)) <> 64 or key_hash glob '*[^0-9a-f]*' or
        typeof(station_id) <> 'text' or length(cast(station_id as blob)) > 64 or
        typeof(owner_hash) <> 'text' or length(cast(owner_hash as blob)) <> 64 or owner_hash glob '*[^0-9a-f]*' or
        typeof(created_at) not in ('integer','real') or created_at < 0 or created_at > :timestamp or
        not exists (select 1 from stations s where s.id = station_id and
            s.kind = 'temporary' and s.owner_hash = station_creation_keys.owner_hash)) or
    ((select count(*) from station_creation_keys) > :temporary) or
    exists(select 1 from station_queue where
        typeof(station_id) <> 'text' or length(cast(station_id as blob)) > 64 or
        instr(station_id,char(0)) > 0 or
        typeof(position) <> 'integer' or position < 0 or position >= :queue or
        typeof(track_id) <> 'text' or length(cast(track_id as blob)) > :route_id or
        instr(track_id,char(0)) > 0 or
        not exists (select 1 from stations s where s.id = station_id)) or
    ((select count(*) from station_queue) > :queue * (:temporary + 1))

select
    exists(select 1 from likes where length(cast(track_id as blob)) > :route_id or
        instr(track_id,char(0)) > 0 or typeof(track_id) <> 'text' or
        typeof(liked) <> 'integer' or liked < 0 or liked >= :revision_limit or
        typeof(disliked) <> 'integer' or disliked < 0 or disliked >= :revision_limit or
        typeof(updated_at) not in ('integer','real') or updated_at < 0 or updated_at > :timestamp) or
    exists(select 1 from skip_counts where length(cast(track_id as blob)) > :route_id or
        instr(track_id,char(0)) > 0 or typeof(track_id) <> 'text' or
        typeof(skip_count) <> 'integer' or skip_count < 0 or skip_count >= :revision_limit) or
    ((select count(*) from likes) > :tracks) or
    ((select count(*) from skip_counts) > :tracks) or
    exists(select 1 from app_metadata where length(cast(key as blob)) > :field_bytes or
        length(cast(value as blob)) > :field_bytes or instr(key,char(0)) > 0 or instr(value,char(0)) > 0 or
        typeof(key) <> 'text' or typeof(value) <> 'text') or
    ((select count(*) from app_metadata) > 32)

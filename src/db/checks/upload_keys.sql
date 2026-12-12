select
    exists(select 1 from song_upload_keys where
        typeof(id) <> 'text' or length(cast(id as blob)) <> 32 or id glob '*[^0-9a-f]*' or
        typeof(token_hash) <> 'text' or length(cast(token_hash as blob)) <> 64 or token_hash glob '*[^0-9a-f]*' or
        typeof(owner_hash) <> 'text' or length(cast(owner_hash as blob)) <> 64 or owner_hash glob '*[^0-9a-f]*' or
        typeof(name) <> 'text' or length(name) not between 1 and 80 or length(cast(name as blob)) > 320 or instr(name,char(0)) > 0 or
        typeof(created_at) <> 'integer' or created_at < 0 or created_at > :timestamp or
        typeof(expires_at) <> 'integer' or expires_at <= created_at or expires_at > :timestamp or
        expires_at-created_at > :lifetime) or
    ((select count(*) from song_upload_keys) > :keys) or
    exists(select owner_hash from song_upload_keys group by owner_hash having count(*) > :per_owner)

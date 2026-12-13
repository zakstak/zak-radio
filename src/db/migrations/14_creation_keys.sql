create table if not exists station_creation_keys (
    key_hash text primary key
        check(length(key_hash)=64 and key_hash not glob '*[^0-9a-f]*'),
    station_id text not null unique references stations(id) on delete cascade,
    owner_hash text not null
        check(length(owner_hash)=64 and owner_hash not glob '*[^0-9a-f]*'),
    created_at real not null
);

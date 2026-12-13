drop table if exists stations_migrating;
create table stations_migrating (
    id text primary key,
    kind text not null check(kind in ('shared', 'temporary')),
    owner_hash text not null default '',
    track_id text not null,
    position real not null default 0,
    playing integer not null default 0,
    repeat_one integer not null default 0,
    shuffle integer not null default 0,
    created_at real not null,
    updated_at real not null,
    track_changed_at real not null,
    expires_at real,
    revision integer not null default 1,
    check((kind = 'shared' and owner_hash = '' and expires_at is null) or
          (kind = 'temporary' and owner_hash <> '' and expires_at is not null))
);

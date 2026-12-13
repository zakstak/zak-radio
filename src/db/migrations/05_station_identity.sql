drop trigger if exists temporary_station_capacity;

create table stations_v5 (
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
    check((id='main' and kind='shared' and owner_hash='' and expires_at is null) or
          (id<>'main' and kind='temporary' and owner_hash<>'' and expires_at is not null))
);

insert into stations_v5
    (id, kind, owner_hash, track_id, position, playing, repeat_one, shuffle,
     created_at, updated_at, track_changed_at, expires_at, revision)
 select id, 'shared', '', track_id, position, playing, repeat_one, shuffle,
        created_at, updated_at, track_changed_at, null, revision
 from stations where id='main';

insert into stations_v5
    (id, kind, owner_hash, track_id, position, playing, repeat_one, shuffle,
     created_at, updated_at, track_changed_at, expires_at, revision)
 select id, kind, owner_hash, track_id, position, playing, repeat_one, shuffle,
        created_at, updated_at, track_changed_at, expires_at, revision
 from stations where id<>'main' and kind='temporary';

drop table stations;

alter table stations_v5 rename to stations;

insert into app_metadata(key, value) values ('track_stats_revision', '0')
    on conflict(key) do nothing;

drop trigger if exists temporary_station_capacity;

create table stations_v6 (
    id text primary key,
    kind text not null check(kind in ('shared', 'temporary')),
    owner_hash text not null default '', track_id text not null,
    position real not null default 0, playing integer not null default 0,
    repeat_one integer not null default 0, shuffle integer not null default 0,
    created_at real not null, updated_at real not null, track_changed_at real not null,
    expires_at real, revision integer not null default 1,
    check((id='main' and kind='shared' and owner_hash='' and expires_at is null) or
          (id<>'main' and kind='temporary' and owner_hash<>'' and expires_at is not null
           and length(id) in (12,32) and id not glob '*[^0-9a-f]*'))
);

insert into stations_v6 select * from stations where id='main' or
    (kind='temporary' and length(id) in (12,32) and id not glob '*[^0-9a-f]*');

drop table stations;

alter table stations_v6 rename to stations;

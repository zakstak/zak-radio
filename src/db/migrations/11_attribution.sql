drop trigger if exists temporary_station_capacity;

create table stations_v11 (
    id text primary key,
    kind text not null check(kind in ('shared', 'temporary')),
    owner_hash text not null default '', track_id text not null,
    position real not null default 0, playing integer not null default 0,
    repeat_one integer not null default 0, shuffle integer not null default 0,
    created_at real not null, updated_at real not null, track_changed_at real not null,
    expires_at real, revision integer not null default 1,
    creator_bucket text not null default '',
    check((id='main' and kind='shared' and owner_hash='' and creator_bucket='' and expires_at is null) or
          (id<>'main' and kind='temporary' and length(owner_hash)=64
           and owner_hash not glob '*[^0-9a-f]*' and length(creator_bucket)=64
           and creator_bucket not glob '*[^0-9a-f]*' and expires_at is not null
           and length(id) in (12,32) and id not glob '*[^0-9a-f]*'))
);

insert into stations_v11
    (id, kind, owner_hash, track_id, position, playing, repeat_one, shuffle,
     created_at, updated_at, track_changed_at, expires_at, revision, creator_bucket)
 select id, kind, owner_hash, track_id, position, playing, repeat_one, shuffle,
        created_at, updated_at, track_changed_at, expires_at, revision, creator_bucket
 from stations
 where id='main' or
  (kind='temporary' and length(owner_hash)=64 and owner_hash not glob '*[^0-9a-f]*'
   and length(creator_bucket)=64 and creator_bucket not glob '*[^0-9a-f]*');

drop table stations;

alter table stations_v11 rename to stations;

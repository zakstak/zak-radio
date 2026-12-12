create table if not exists station_queue (
    station_id text not null references stations(id) on delete cascade,
    position integer not null check(position between 0 and 99),
    track_id text not null,
    primary key(station_id, position)
);

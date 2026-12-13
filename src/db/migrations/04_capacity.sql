create trigger temporary_station_capacity
before insert on stations
when new.kind='temporary' and
    (select count(*) from stations where kind='temporary') >= 100
begin
    select raise(abort, 'temporary station capacity reached');
end;

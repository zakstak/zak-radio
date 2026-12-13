create trigger temporary_station_capacity before insert on stations
    when new.kind='temporary' and (
        (select count(*) from stations where kind='temporary') >= 100 or
        (new.creator_bucket<>'' and
         (select count(*) from stations
          where kind='temporary' and creator_bucket=new.creator_bucket) >= 5)
    )
    begin select raise(abort, 'temporary station capacity reached'); end;

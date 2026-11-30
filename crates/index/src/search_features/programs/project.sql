INSERT INTO results
SELECT ?,row_number() OVER(ORDER BY __ORDER__)-1,id FROM (
 WITH matches AS NOT MATERIALIZED (
   SELECT e.* FROM search_entry e WHERE __PREDICATE__
 ), grouped AS (
   SELECT e.*,row_number() OVER(
     PARTITION BY launch_key ORDER BY __REPRESENTATIVE__
   ) AS program_duplicate FROM matches e WHERE launch_key IS NOT NULL
 )
 SELECT e.*,1 AS program_duplicate FROM matches e WHERE launch_key IS NULL
 UNION ALL SELECT * FROM grouped WHERE program_duplicate=1
) e

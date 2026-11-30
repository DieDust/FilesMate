CREATE TEMP TABLE program_entry(
 id INTEGER PRIMARY KEY CHECK(id<0),path BLOB UNIQUE NOT NULL,parent BLOB NOT NULL,root BLOB NOT NULL,
 epoch INTEGER NOT NULL,json TEXT NOT NULL,namekey TEXT NOT NULL,pathkey TEXT NOT NULL,scopepath BLOB NOT NULL,
 ext TEXT NOT NULL,dir INTEGER NOT NULL,size INTEGER NOT NULL,modified INTEGER NOT NULL,identity TEXT NOT NULL,
 refresh INTEGER NOT NULL,pathtext TEXT NOT NULL,launch_key TEXT,source INTEGER NOT NULL,aliases TEXT NOT NULL,
 registered INTEGER NOT NULL,hidden_parent INTEGER NOT NULL
);
CREATE INDEX temp.program_path ON program_entry(path,identity);
CREATE TEMP VIEW search_entry AS
 SELECT e.id,e.path,e.parent,e.root,e.epoch,e.json,e.namekey,e.pathkey,e.scopepath,e.ext,e.dir,e.size,e.modified,
        e.identity,e.refresh,e.pathtext,p.launch_key,coalesce(p.source,100) AS source,
        coalesce(p.aliases,'[]') AS aliases,coalesce(p.registered,0) AS is_program,0 AS catalog_only,
        coalesce(p.hidden_parent,0) AS program_hidden_parent
 FROM entry e LEFT JOIN program_entry p ON p.path=e.path AND p.identity=e.identity
   AND p.size=e.size AND p.modified=e.modified
 UNION ALL
 SELECT p.id,p.path,p.parent,p.root,p.epoch,p.json,p.namekey,p.pathkey,p.scopepath,p.ext,p.dir,p.size,p.modified,
        p.identity,p.refresh,p.pathtext,p.launch_key,p.source,p.aliases,p.registered,1 AS catalog_only,p.hidden_parent
 FROM program_entry p WHERE p.registered=1 AND NOT EXISTS(
   SELECT 1 FROM entry e WHERE e.path=p.path AND e.refresh>=0
     AND EXISTS(SELECT 1 FROM roots r WHERE r.path=e.root AND r.epoch=e.epoch));

CREATE TEMP TABLE program_diagnostic(ordinal INTEGER PRIMARY KEY CHECK(ordinal>=0 AND ordinal<33),generation TEXT NOT NULL,severity TEXT NOT NULL,detail TEXT NOT NULL);

CREATE TABLE durable_format(version INTEGER PRIMARY KEY CHECK(version=4));
INSERT INTO durable_format VALUES(4);
CREATE TABLE logical_roots(
 id INTEGER PRIMARY KEY CHECK(id>0),
 anchor BLOB NOT NULL CHECK(length(anchor)>0 AND length(anchor)<=65534 AND length(anchor)%2=0),
 volume BLOB NOT NULL CHECK(length(volume)=8),
 file_id BLOB NOT NULL CHECK(length(file_id)=16),
 last_epoch INTEGER NOT NULL DEFAULT 0 CHECK(last_epoch>=0),
 active_root INTEGER REFERENCES roots(id),
 published_root INTEGER REFERENCES roots(id),
 observed_root INTEGER REFERENCES roots(id),
 observation_revision INTEGER NOT NULL DEFAULT 0 CHECK(observation_revision>=0),
 state INTEGER NOT NULL DEFAULT 0 CHECK(state BETWEEN 0 AND 6),
 failure TEXT CHECK(failure IS NULL OR length(CAST(failure AS BLOB))<=16384),
 issues INTEGER NOT NULL DEFAULT 0 CHECK(issues>=0),
 state_revision INTEGER NOT NULL DEFAULT 0 CHECK(state_revision>=0),
 publication_revision INTEGER NOT NULL DEFAULT 0 CHECK(publication_revision>=0),
 CHECK(observed_root IS NULL OR published_root IS NULL),
 CHECK(active_root IS NULL OR state=1),
 CHECK(state!=4 OR failure IS NOT NULL)
);
CREATE TABLE generations(
 root INTEGER PRIMARY KEY REFERENCES roots(id),
 logical_id INTEGER NOT NULL REFERENCES logical_roots(id),
 epoch INTEGER NOT NULL CHECK(epoch>0),
 state INTEGER NOT NULL CHECK(state BETWEEN 1 AND 6),
 failure TEXT CHECK(failure IS NULL OR length(CAST(failure AS BLOB))<=16384),
 observed_issues INTEGER CHECK(observed_issues IS NULL OR observed_issues>0),
 sealed_revision INTEGER CHECK(sealed_revision IS NULL OR sealed_revision>=0),
 UNIQUE(logical_id,epoch),
 CHECK((observed_issues IS NOT NULL)=(state=6 AND sealed_revision IS NOT NULL)),
 CHECK((state IN (2,3) AND sealed_revision IS NOT NULL) OR (state=6) OR (state NOT IN (2,3,6) AND sealed_revision IS NULL)),
 CHECK(state!=4 OR failure IS NOT NULL)
);
CREATE TABLE generation_journal(
 root INTEGER PRIMARY KEY REFERENCES generations(root),
 volume_guid TEXT NOT NULL CHECK(length(CAST(volume_guid AS BLOB)) BETWEEN 1 AND 1024),
 filesystem TEXT NOT NULL CHECK(filesystem='NTFS'),
 scan_start_usn INTEGER NOT NULL CHECK(scan_start_usn>=0),
 source_policy BLOB NOT NULL CHECK(length(source_policy) BETWEEN 1 AND 65536)
);
CREATE TABLE selection_sets(
 id INTEGER PRIMARY KEY,
 owner BLOB NOT NULL CHECK(length(owner)=16),
 panel BLOB NOT NULL CHECK(length(panel)=16),
 incarnation BLOB NOT NULL UNIQUE CHECK(length(incarnation)=16),
 logical_id INTEGER NOT NULL REFERENCES logical_roots(id),
 generation INTEGER NOT NULL REFERENCES generations(root),
 epoch INTEGER NOT NULL CHECK(epoch>0),
 root_revision INTEGER NOT NULL CHECK(root_revision>=0),
 revision INTEGER NOT NULL CHECK(revision>0),
 count INTEGER NOT NULL CHECK(count>=0),
 active INTEGER NOT NULL CHECK(active IN(0,1)),
 UNIQUE(owner,panel,active)
);
CREATE INDEX selection_generation ON selection_sets(generation);
CREATE TABLE selection_roots(
 set_id INTEGER NOT NULL REFERENCES selection_sets(id),
 generation INTEGER NOT NULL REFERENCES generations(root),
 epoch INTEGER NOT NULL CHECK(epoch>0),
 root_revision INTEGER NOT NULL CHECK(root_revision>=0),
 PRIMARY KEY(set_id,generation)
) WITHOUT ROWID;
CREATE INDEX selection_root_generation ON selection_roots(generation);
CREATE TABLE selection_members(
 set_id INTEGER NOT NULL,
 generation INTEGER NOT NULL,
 location INTEGER NOT NULL,
 PRIMARY KEY(set_id,location),
 FOREIGN KEY(set_id,generation) REFERENCES selection_roots(set_id,generation),
 FOREIGN KEY(generation,location) REFERENCES locations(root,id)
) WITHOUT ROWID;
CREATE INDEX selection_location ON selection_members(location);

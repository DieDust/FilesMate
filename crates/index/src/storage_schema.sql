CREATE TABLE IF NOT EXISTS volume_cursor(root BLOB PRIMARY KEY,volume TEXT NOT NULL,journal TEXT NOT NULL,next_usn INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS cursor_checkpoint(root BLOB PRIMARY KEY,json TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS backend(root BLOB PRIMARY KEY,mode TEXT NOT NULL,reason TEXT NOT NULL,volume TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS metadata(key TEXT PRIMARY KEY,value INTEGER NOT NULL); INSERT OR IGNORE INTO metadata VALUES('schema',5);
CREATE TABLE IF NOT EXISTS roots(path BLOB PRIMARY KEY,entry TEXT NOT NULL,epoch INTEGER NOT NULL,state TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS entry(id INTEGER PRIMARY KEY AUTOINCREMENT,path BLOB UNIQUE NOT NULL,parent BLOB NOT NULL CHECK(typeof(parent)='blob' AND length(parent)%2=0),root BLOB NOT NULL,epoch INTEGER NOT NULL,json TEXT NOT NULL,namekey TEXT NOT NULL,pathkey TEXT NOT NULL,scopepath BLOB NOT NULL DEFAULT X'' CHECK(typeof(scopepath)='blob' AND length(scopepath)%2=0),ext TEXT NOT NULL,dir INTEGER NOT NULL,size INTEGER NOT NULL,modified INTEGER NOT NULL,identity TEXT NOT NULL DEFAULT '',refresh INTEGER NOT NULL DEFAULT 0,pathtext TEXT NOT NULL DEFAULT '');
CREATE INDEX IF NOT EXISTS entry_scope ON entry(parent,epoch);
CREATE INDEX IF NOT EXISTS entry_scope_path ON entry(scopepath,epoch);
CREATE INDEX IF NOT EXISTS entry_name ON entry(namekey);
CREATE INDEX IF NOT EXISTS entry_root ON entry(root,epoch);
CREATE INDEX IF NOT EXISTS entry_identity ON entry(identity);
CREATE VIRTUAL TABLE IF NOT EXISTS entry_fts USING fts5(namekey,content='entry',content_rowid='id',tokenize='trigram');
CREATE TRIGGER IF NOT EXISTS entry_ai AFTER INSERT ON entry BEGIN INSERT INTO entry_fts(rowid,namekey) VALUES(new.id,new.namekey); END;
CREATE TRIGGER IF NOT EXISTS entry_ad AFTER DELETE ON entry BEGIN INSERT INTO entry_fts(entry_fts,rowid,namekey) VALUES('delete',old.id,old.namekey); END; DROP TRIGGER IF EXISTS entry_au;
CREATE TRIGGER IF NOT EXISTS entry_au_name AFTER UPDATE ON entry WHEN old.namekey IS NOT new.namekey OR old.id IS NOT new.id BEGIN INSERT INTO entry_fts(entry_fts,rowid,namekey) VALUES('delete',old.id,old.namekey); INSERT INTO entry_fts(rowid,namekey) VALUES(new.id,new.namekey); END; 

-- Capacity recovery protocol: every committed entry mutation invalidates prior
-- cursor proof atomically. Failure to allocate this marker aborts the mutation.
CREATE TABLE IF NOT EXISTS index_dirty(root BLOB PRIMARY KEY NOT NULL);
-- First adoption cannot vouch for proofs created without these triggers.
INSERT OR IGNORE INTO index_dirty(root) SELECT root FROM cursor_checkpoint
WHERE NOT EXISTS(SELECT 1 FROM metadata WHERE key='capacity_dirty_protocol' AND value=1);
INSERT OR IGNORE INTO metadata(key,value) VALUES('capacity_dirty_protocol',1);
DELETE FROM cursor_checkpoint WHERE root IN (SELECT root FROM index_dirty);
DELETE FROM volume_cursor WHERE root IN (SELECT root FROM index_dirty);
-- Replace legacy conflict-policy triggers atomically in the owning install transaction.
DROP TRIGGER IF EXISTS index_dirty_insert;
DROP TRIGGER IF EXISTS index_dirty_update;
DROP TRIGGER IF EXISTS index_dirty_delete;
CREATE TRIGGER index_dirty_insert AFTER INSERT ON entry BEGIN
 INSERT INTO index_dirty(root) SELECT new.root WHERE NOT EXISTS(SELECT 1 FROM index_dirty WHERE root=new.root);
 DELETE FROM cursor_checkpoint WHERE root=new.root;
 DELETE FROM volume_cursor WHERE root=new.root;
END;
CREATE TRIGGER index_dirty_update AFTER UPDATE ON entry BEGIN
 INSERT INTO index_dirty(root) SELECT old.root WHERE NOT EXISTS(SELECT 1 FROM index_dirty WHERE root=old.root);
 DELETE FROM cursor_checkpoint WHERE root=old.root;
 DELETE FROM volume_cursor WHERE root=old.root;
 INSERT INTO index_dirty(root) SELECT new.root WHERE NOT EXISTS(SELECT 1 FROM index_dirty WHERE root=new.root);
 DELETE FROM cursor_checkpoint WHERE root=new.root;
 DELETE FROM volume_cursor WHERE root=new.root;
END;
CREATE TRIGGER index_dirty_delete AFTER DELETE ON entry BEGIN
 INSERT INTO index_dirty(root) SELECT old.root WHERE NOT EXISTS(SELECT 1 FROM index_dirty WHERE root=old.root);
 DELETE FROM cursor_checkpoint WHERE root=old.root;
 DELETE FROM volume_cursor WHERE root=old.root;
END;

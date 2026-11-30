using Lertaro.Core.Indexer.Usn;
using Lertaro.Core.IndexV2;
using Lertaro.Core.IndexV2.Persistence;
namespace Lertaro.Core.DriveMonitoring;
// Exact full-ID app-output exclusion, not a general indexing/filter engine.
// Dedicated container covers all current/future source children. Boundary moves fail closed.
internal sealed class ProductOutputExclusion {
 readonly bool nested;readonly UInt128 root;readonly HashSet<UInt128> directories=new();readonly HashSet<UInt128> ownedFiles=new();
 internal ProductOutputExclusion(UInt128 root,bool nested=false){this.nested=nested;if(root==0)throw new ArgumentException("output_root");this.root=root;directories.Add(root);}
 internal void SeedKnownDirectories(IEnumerable<UInt128> ids){foreach(var id in ids){if(id==0)throw new InvalidDataException("output_directory_identity");directories.Add(id);}}
 void Seed(IEnumerable<(UInt128 id,UInt128 parent,bool dir)> rows){var children=new Dictionary<UInt128,List<UInt128>>();foreach(var r in rows)if(r.dir&&r.id!=r.parent){if(!children.TryGetValue(r.parent,out var list))children[r.parent]=list=new();list.Add(r.id);}var queue=new Queue<UInt128>();queue.Enqueue(root);while(queue.TryDequeue(out var id))if(children.TryGetValue(id,out var list))foreach(var child in list)if(directories.Add(child))queue.Enqueue(child);}
 internal void FilterInitial(FileRecordStore store){if(store.RootId==root)throw new InvalidDataException("output_equals_source");Seed(store.IndexRows.Select(r=>(r.Id,r.ParentId,r.IsDirectory)));store.RemoveScanRows(r=>{var exclude=directories.Contains(r.Id)&&r.IsDirectory||directories.Contains(r.ParentId);if(exclude&&!r.IsDirectory)ownedFiles.Add(r.Id);return exclude;});}
 internal void ScrubCold(LiveIndex live)
 {
     // The snapshot already stores child adjacency. Walk only the owned output tree.
     var excluded = live.Read((snapshot, _) =>
     {
         var pending = new Queue<UInt128>(directories);
         var affected = new HashSet<int>();
         void Visit(int row, bool include)
         {
             var id = snapshot.Ids[row];
             if (include) affected.Add(row);
             if (snapshot.IsDirectory(row))
             {
                 if (directories.Add(id)) pending.Enqueue(id);
             }
             else if (include) ownedFiles.Add(id);
         }

         // A missing snapshot parent can still be one of the confirmed output directories.
         // Orphan rows are indexed separately from the normal child arrays.
         do
         {
             while (pending.TryDequeue(out var folder))
             {
                 for (int row = snapshot.FirstRowForId(folder);
                      row >= 0 && row < snapshot.Count && snapshot.Ids[row] == folder; row++)
                 {
                     if (folder == root) affected.Add(row);
                     if (!snapshot.IsDirectory(row)) continue;
                     foreach (int child in snapshot.ChildrenOf(row)) Visit(child, true);
                 }
             }
             foreach (int orphan in snapshot.OrphanRows)
                 if (!affected.Contains(orphan) && directories.Contains(snapshot.GetParentId(orphan)))
                     Visit(orphan, true);
         } while (pending.Count > 0);
         return affected;
     });
     if (excluded.Count == 0) return;
     live.Mutate((_, delta) =>
     {
         foreach (int row in excluded.Order())
             if (!delta.IsVisiblyDeleted(row)) delta.TombstoneCascade(row);
     });
 }
 internal List<ParsedUsnRecord> Filter(IReadOnlyList<ParsedUsnRecord> batch){
 var result=new List<ParsedUsnRecord>(batch.Count);
 // Validate the whole batch before allowing any original Apply operation.
 foreach(var r in batch){bool under=directories.Contains(r.ParentFileReferenceNumber);bool dir=(r.FileAttributes&(uint)FileAttributes.Directory)!=0;
 if(r.FileReferenceNumber==root){if((r.Reason&(Win32Api.USN_REASON_FILE_DELETE|Win32Api.USN_REASON_RENAME_OLD_NAME|Win32Api.USN_REASON_RENAME_NEW_NAME))!=0)throw new InvalidDataException("output_root_changed");continue;}
 if(dir&&(under||directories.Contains(r.FileReferenceNumber))){
 if(!nested||!under||(r.FileAttributes&(uint)FileAttributes.ReparsePoint)!=0||(r.Reason&(Win32Api.USN_REASON_RENAME_OLD_NAME|Win32Api.USN_REASON_RENAME_NEW_NAME|Win32Api.USN_REASON_HARD_LINK_CHANGE))!=0)throw new InvalidDataException("output_directory_topology_changed");
 directories.Add(r.FileReferenceNumber);continue;
 }
 if((under||ownedFiles.Contains(r.FileReferenceNumber))&&(r.Reason&Win32Api.USN_REASON_HARD_LINK_CHANGE)!=0)throw new InvalidDataException("output_alias_ambiguous");
 if(!under&&ownedFiles.Contains(r.FileReferenceNumber)&&(r.Reason&(Win32Api.USN_REASON_HARD_LINK_CHANGE|Win32Api.USN_REASON_RENAME_NEW_NAME|Win32Api.USN_REASON_FILE_CREATE))!=0)throw new InvalidDataException("output_alias_crosses_boundary");
 if(under){ownedFiles.Add(r.FileReferenceNumber);continue;}result.Add(r);
 }
 return result;
 }
 // Reconciler may discover other aliases for an OUTSIDE hard-link event. Rather than
 // expose a newly reintroduced protected alias, reject publication of that source.
 internal void AssertNoReintroducedOutput(LiveIndex live){bool invalid=live.Read((s,d)=>d.Added.Any(r=>!r.Removed&&(directories.Contains(r.ParentFrn)||directories.Contains(r.Id))));if(invalid)throw new InvalidDataException("output_reintroduced_by_reconcile");}
}

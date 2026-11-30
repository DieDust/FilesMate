using Lertaro.Core.Indexer.Usn;
using Lertaro.Core.IndexV2;
using Lertaro.Core.IndexV2.Persistence;
namespace Lertaro.Core.DriveMonitoring;

// Isolated policy owner; caller supplies a freshly verified single-source index and bound monitor.
// No service discovery, volume opening, rebuilding, or journal creation exists in this class.
internal sealed partial class ReadOnlySingleSourceOwner : IAsyncDisposable {
 internal sealed class QueryBusyException : Exception {}
 readonly object checkpointGate=new();
 readonly LiveIndex liveRevisionSource;
 readonly UsnIndexer indexer; readonly UsnMonitor monitor; readonly string drive,path;
 readonly ReadOnlySourceIdentity durableIdentity;
 readonly Func<string> allocateCheckpoint;
 readonly ProductCompoundCheckpointWriter? compoundWriter;
 readonly Action<Action> executeCheckpoint;
 readonly Func<CancellationToken,ProductRetirementScheduler.Report>? maintain;
 long? lastMaintenanceAt;
 internal sealed record MaintenanceObservation(string? PublishedGeneration,ProductRetirementScheduler.Report Result);
 MaintenanceObservation? maintenance;
 internal MaintenanceObservation? Maintenance=>Volatile.Read(ref maintenance);
 internal ProductRetirementScheduler.Report? Retirement=>Maintenance?.Result;
 readonly Func<string,ulong,long,string,(string Path,string Generation)>? publishSourceRecord;
 internal sealed record PublishedGeneration(string SnapshotPath,string? CheckpointPath,ulong JournalId,long Cursor,string? SourceRecordPath=null,string? SourceGeneration=null,long? SnapshotBytes=null);
 PublishedGeneration published=null!;
 internal PublishedGeneration Published=>Volatile.Read(ref published);
 // Invalidation hint only: original engine uses an atomic counter; no batch/query lock.
 internal long? CurrentLiveRevision {get{if(!IsQueryAvailable)return null;long value=liveRevisionSource.Revision;return IsQueryAvailable?value:null;}}
 public string PublishedSnapshotPath=>Published.SnapshotPath;
 public string? PublishedCheckpointPath=>Published.CheckpointPath;
 readonly Func<bool> bindingValid; readonly CancellationTokenSource stop=new();
 readonly TaskCompletionSource checkpointAdmission=new(TaskCreationOptions.RunContinuationsAsynchronously);
 readonly Task scheduler; readonly object closeGate=new();Task? closeTask; volatile string state="starting";
 public bool IsQueryAvailable=>state=="observing"&&Failure==null&&monitor.ReadOnlyFailure==null&&!monitor.ReadOnlyCompletion.IsCompleted;
 public string State=>state; public string? Failure {get;private set;}
 public ulong PersistedJournalId=>Published.JournalId;
 public long PersistedCursor=>Published.Cursor;
 internal ReadOnlySingleSourceOwner(UsnIndexer indexer,UsnMonitor monitor,string drive,string path,Func<bool> bindingValid,ReadOnlySourceIdentity durableIdentity,Func<string>? allocateCheckpoint=null,Action<Action>? executeCheckpoint=null,string? initialSourceRecordPath=null,Func<string,ulong,long,string,(string Path,string Generation)>? publishSourceRecord=null,string? initialSourceGeneration=null,Func<CancellationToken,ProductRetirementScheduler.Report>? maintain=null,ProductCompoundCheckpointWriter? compoundWriter=null,PublishedGeneration? initialPublished=null,bool deferCheckpoints=false) {
 this.compoundWriter=compoundWriter;this.indexer=indexer;this.monitor=monitor;this.drive=drive;this.path=Path.GetFullPath(path);this.bindingValid=bindingValid;this.durableIdentity=durableIdentity;
 // Compatibility default is for previously reviewed QA callers only. Product factory MUST
 // provide the allocator from its ordinary-created, pinned output capability, never the record.
 this.executeCheckpoint=executeCheckpoint??(action=>action());this.publishSourceRecord=publishSourceRecord;this.maintain=maintain;
 this.allocateCheckpoint=allocateCheckpoint??(()=>Path.Combine(Path.GetDirectoryName(this.path)!,Guid.NewGuid().ToString("N")+".idx"));
 if(!monitor.IsBoundReadOnlySource(indexer,drive)||!bindingValid()||indexer._recordIndexes.Count!=1||!indexer._recordIndexes.ContainsKey(drive)||!indexer._driveMetadata.ContainsKey(drive))throw new InvalidOperationException("single_source_binding");
 liveRevisionSource=indexer._recordIndexes[drive];
 using(var header=Snapshot.Open(this.path)){published=new(this.path,null,header.JournalId,header.NextUsn,initialSourceRecordPath,initialSourceGeneration,new FileInfo(this.path).Length);}
 if(initialPublished!=null){if(!StringComparer.OrdinalIgnoreCase.Equals(initialPublished.SnapshotPath,this.path)||initialPublished.JournalId!=published.JournalId||initialPublished.Cursor<published.Cursor||initialPublished.Cursor!=indexer._driveMetadata[drive].NextUsn)throw new InvalidDataException("initial_published_binding");published=initialPublished;}
 if(!deferCheckpoints)EnableCheckpoints();
 monitor.Start();state="observing";scheduler=Schedule();
 }
 internal bool CheckpointsEnabled=>checkpointAdmission.Task.IsCompletedSuccessfully;
 internal void EnableCheckpoints()=>checkpointAdmission.TrySetResult();
 async Task Schedule(){try{await checkpointAdmission.Task.WaitAsync(stop.Token);await Task.Yield();RunMaintenance();while(!stop.IsCancellationRequested){var delay=Task.Delay(TimeSpan.FromSeconds(30),stop.Token);var done=await Task.WhenAny(delay,monitor.ReadOnlyCompletion);if(done==monitor.ReadOnlyCompletion){if(!stop.IsCancellationRequested){Failure=monitor.ReadOnlyFailure??"observer_ended";state="needs_attention";}return;}await delay;if(!IsQueryAvailable)throw new InvalidOperationException("observer_unavailable");Checkpoint();}}catch(OperationCanceledException)when(stop.IsCancellationRequested){}catch{Failure??="checkpoint_failure";state="needs_attention";monitor.Dispose();}}
 internal T WithQuery<T>(Func<LiveIndex,T> query,CancellationToken? boundedQuery=null){T answer=default!;
 Action run=()=>{if(!IsQueryAvailable)throw new InvalidOperationException("source_unavailable");answer=query(indexer._recordIndexes[drive]);if(!IsQueryAvailable)throw new InvalidOperationException("source_retired");};
 if(boundedQuery is {} cancel){if(!monitor.TryRunReadOnlyQuery(run,cancel))throw new QueryBusyException();}else monitor.RunReadOnlyCheckpoint(run);return answer;}
 internal static string CheckpointFailureCode(Exception error)
 {
  string? operation=null;
  for(Exception? current=error;current!=null;current=current.InnerException)
  {
   if(current is OutOfMemoryException)return "memory_allocation_failed";
   if(current is ProductCompoundCheckpointWriter.SaveException save)operation=save.Message;
   if(current is InvalidDataException && current.Message is ProductIndexStorage.LimitReached or "snapshot_write_budget_exceeded" or "snapshot_retained_budget_exceeded" or "snapshot_volume_free_reserve" or "snapshot_budget_unknown" or "snapshot_budget_policy_changed" or "snapshot_budget_witness_mismatch" or "compound_commit_outcome_unknown" or "compound_reconciliation_required" or "compound_commit_conflict" or "compound_commit_cursor_regressed")return current.Message;
   if(current is UnauthorizedAccessException)return "checkpoint_access_denied";
   int native=current is System.ComponentModel.Win32Exception win32?win32.NativeErrorCode:
       current is IOException&&(current.HResult&unchecked((int)0xffff0000))==unchecked((int)0x80070000)?current.HResult&0xffff:0;
   if(native is 39 or 112)return "checkpoint_disk_full";
   if(native is 32 or 33)return "checkpoint_busy";
   if(native==5)return "checkpoint_access_denied";
  }
  return operation??"checkpoint_failure";
 }
 void Checkpoint(bool final=false)
 {
  lock(checkpointGate)
  {
   var writer=compoundWriter;
   ProductCompoundCheckpointWriter.PeriodicCheck? periodic=final?null:
       new(Environment.TickCount64,monitor.ReadOnlyCheckpointFloor);
   bool wroteCheckpoint=false;
   if(writer==null||writer.ShouldSave(liveRevisionSource.Revision,monitor.ReadOnlyObservedCursor,periodic))
   {
    try
    {
     executeCheckpoint(()=>{
      if(writer!=null)wroteCheckpoint=PersistCompound(writer,periodic);
      else
      {
       wroteCheckpoint=PersistV1(final);
       if(wroteCheckpoint)ProductLiveSourceFactory.ReleaseBulkHeap();
      }
     });
    }
    catch(Exception error)
    {
     string code=CheckpointFailureCode(error);
     if(code!=ProductIndexStorage.LimitReached && (final||writer==null||code!="checkpoint_busy")){Failure??=code;state="needs_attention";throw;}
    }
   }
   if(!final)RunMaintenance(wroteCheckpoint);
  }
 }
 // Maintenance is best effort and is separate from publication and query readiness.
 void RunMaintenance(bool afterCheckpoint=false)
 {
  if(maintain==null||stop.IsCancellationRequested)return;
  long now=Environment.TickCount64;
  if(!afterCheckpoint && lastMaintenanceAt is long last && now-last<ProductCompoundCheckpointWriter.SaveIntervalMs)return;
  lastMaintenanceAt=now;
  var generation=Published.SourceGeneration;
  Volatile.Write(ref maintenance,new(generation,new("running")));
  ProductRetirementScheduler.Report result;
  try
  {
   using var budget=CancellationTokenSource.CreateLinkedTokenSource(stop.Token);
   budget.CancelAfter(TimeSpan.FromSeconds(5));
   result=maintain(budget.Token);
  }
  catch(Exception e){result=new("deferred_"+e.GetType().Name);}
  Volatile.Write(ref maintenance,new(generation,result));
 }
 bool PersistCompound(ProductCompoundCheckpointWriter writer,ProductCompoundCheckpointWriter.PeriodicCheck? periodic)
 {
  CompactionStamp CaptureStamp()
  {
   RequireV1Authority();
   lock(indexer.LockObj)
   {
    var metadata=indexer._driveMetadata[drive];
    if(metadata.JournalWatermarkPinned)throw new InvalidOperationException("watermark_pinned");
    return new(metadata.JournalId,metadata.NextUsn);
   }
  }

  ProductCompoundCheckpointWriter.Cut cut=default;
  monitor.RunReadOnlyCheckpoint(()=>cut=writer.Capture(liveRevisionSource,CaptureStamp(),periodic));
  if (cut.Merge)
  {
   using var pause=monitor.PauseReadOnlyMutations();
   CompactionStamp stamp=default;
   monitor.RunReadOnlyCheckpoint(()=>stamp=CaptureStamp());
   var result=writer.Compact(liveRevisionSource,stamp,action=>monitor.RunReadOnlyCheckpoint(()=>{
    RequireV1Authority();
    action();
   }));
   Volatile.Write(ref published,result);
   ProductLiveSourceFactory.ReleaseBulkHeap();
  }
  else if(cut.Publish!=null)
  {
   var result=cut.Publish();
   RequireV1Authority();
   Volatile.Write(ref published,result);
  }
  return cut.Merge||cut.Publish!=null;
 }
 public ValueTask DisposeAsync(){lock(closeGate)return new ValueTask(closeTask??=CloseCore());}
 async Task CloseCore(){state="closing_pending";stop.Cancel();
 // Original Dispose's bounded join is NOT evidence of release. Await actual loop below.
 monitor.Dispose();try{await monitor.ReadOnlyCompletion;}catch(OperationCanceledException){}await scheduler;
 try{if(CheckpointsEnabled&&Failure==null&&monitor.ReadOnlyFailure==null)Checkpoint(final:true);else Failure??=monitor.ReadOnlyFailure;}catch{Failure??="final_checkpoint_failure";}
 indexer.Dispose();stop.Dispose();state="closed";
 }
}



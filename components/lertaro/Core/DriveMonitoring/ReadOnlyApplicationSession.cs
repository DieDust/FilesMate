using Lertaro.Core.IndexV2;
namespace Lertaro.Core.DriveMonitoring;

// Lifecycle only: the authenticated launch factory must validate SourceRecord,
// source/volume identity, journal retention, and construct the strict owner first.
// No pipe request or query-page disposal can own/stop this application session.
internal sealed class ReadOnlyApplicationSession : IAsyncDisposable {
 readonly ReadOnlySingleSourceOwner owner;
 internal CompoundSourceRecord? RestoredCompound {get;}
 internal bool VerifiedPreviousFallback{get;}internal string? RestoredGeneration{get;}internal long? RestoredAppliedUsn{get;}
 readonly CancellationTokenSource stop=new();
 readonly object gate=new();
 readonly Task watch;
 readonly IDisposable? parentPin;
 Task? closing;
 int stopping;
 internal bool IsQueryAvailable=>Volatile.Read(ref stopping)==0&&owner.IsQueryAvailable;
 internal string State=>Volatile.Read(ref stopping)!=0&&owner.State!="closed"?"closing_pending":owner.State;
 internal string? Failure=>owner.Failure;
 internal long? CurrentLiveRevision=>IsQueryAvailable?owner.CurrentLiveRevision:null;
 internal ReadOnlySingleSourceOwner.MaintenanceObservation? Maintenance=>owner.Maintenance;
 internal ReadOnlySingleSourceOwner.PublishedGeneration Published=>owner.Published;
 // parentEnded must represent the SAME retained process validated by launch security,
 // not a PID polled/reopened later. Optional pin is released after owner actual close.
 internal ReadOnlyApplicationSession(ReadOnlySingleSourceOwner owner,Task parentEnded,IDisposable? parentPin=null,bool verifiedPreviousFallback=false,string? restoredGeneration=null,long? restoredAppliedUsn=null,CompoundSourceRecord? restoredCompound=null){
 RestoredCompound=restoredCompound;this.owner=owner;this.parentPin=parentPin;VerifiedPreviousFallback=verifiedPreviousFallback;RestoredGeneration=restoredGeneration;RestoredAppliedUsn=restoredAppliedUsn;var start=new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);watch=WatchParent(parentEnded,start.Task);start.SetResult();
 }
 async Task WatchParent(Task ended,Task initialized){
 await initialized;
 try {var cancel=Task.Delay(Timeout.InfiniteTimeSpan,stop.Token);if(await Task.WhenAny(ended,cancel)==ended){try{await ended;}catch{/* Lost parent authority is also stop. */}_=DisposeAsync();}}
 catch(OperationCanceledException)when(stop.IsCancellationRequested){}
 }
 // The endpoint must authenticate/filter BEFORE releasing any privileged names.
 // byte[] forces materialization under original owner gate; no live/lazy view escapes.
 internal byte[] QueryBuffer(Func<LiveIndex,byte[]> build,CancellationToken? boundedQuery=null){
 if(!IsQueryAvailable)throw new InvalidOperationException("source_unavailable");
 return owner.WithQuery(live=>{if(!IsQueryAvailable)throw new InvalidOperationException("source_retired");var bytes=build(live);if(bytes.Length>16*1024*1024)throw new InvalidOperationException("response_budget");if(!IsQueryAvailable)throw new InvalidOperationException("source_retired");return bytes;},boundedQuery);
 }
 internal (int Files,int Dirs)? TryCounts(){
 if(!IsQueryAvailable)return null;
 using var budget=new CancellationTokenSource(TimeSpan.FromMilliseconds(20));
 try{return owner.WithQuery(live=>live.GetCounts(),budget.Token);}
 catch(Exception e)when(e is OperationCanceledException or ReadOnlySingleSourceOwner.QueryBusyException or InvalidOperationException){return null;}
 }
 // Endpoint must recheck revision/health under owner gate immediately before send.
 public ValueTask DisposeAsync(){lock(gate)return new ValueTask(closing??=CloseCore());}
 async Task CloseCore(){Interlocked.Exchange(ref stopping,1);stop.Cancel();await watch;
 // No timeout falsely becomes Closed. If native read does not return, this stays pending.
 try{await owner.DisposeAsync();}catch{(parentPin as ICommittedOwnerLifetime)?.RetainUnknown();throw;}(parentPin as ICommittedOwnerLifetime)?.ConfirmOwnerClosed();parentPin?.Dispose();stop.Dispose();
 }
}



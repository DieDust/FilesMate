namespace Lertaro.Core.DriveMonitoring;
// One recoverable retirement per successful ordinary output action. Never deletes bytes.
internal static class ProductRetirementScheduler {
 static readonly System.Collections.Concurrent.ConcurrentDictionary<string,int> turns=new(StringComparer.OrdinalIgnoreCase);
 internal sealed record Report(string State,string? Generation=null,int Pending=0);
 internal static Report Run(string root,CancellationToken cancel){
  try{
   if(!File.Exists(Path.Combine(root,ProductCommitNamespace.CommitName))||!File.Exists(Path.Combine(root,"ownership-ledger.json")))return new("not_published");
   ProductSnapshotWriteScope.CompleteRegistered(root,cancel);
   var tickets=ProductGenerationOwnershipLedger.Load(root,cancel);ProductSourceRecord current;ProductSourceRecord? previous;string digest;
   using(var gate=ProductCommitNamespace.Gate(root,false,cancel)){using var pin=ProductCommitNamespace.PinFile(Path.Combine(root,ProductCommitNamespace.CommitName));(current,previous)=ProductSourceRecord.LoadCommit(pin);digest=RecoverableGenerationRetirement.CurrentDigestForHeldGate(root);}
   var candidates=tickets.Where(t=>t.Record.Generation!=current.Generation&&t.Record.Generation!=previous?.Generation).ToArray();
   if(candidates.Length==0)return new("idle");var start=(uint)turns.AddOrUpdate(root,0,(_,old)=>unchecked(old+1))%(uint)candidates.Length;int attempted=0;
   for(int n=0;n<candidates.Length&&attempted<8;n++){cancel.ThrowIfCancellationRequested();var ticket=candidates[(int)((start+(uint)n)%(uint)candidates.Length)];var state=RecoverableGenerationRetirement.InspectIntent(ticket,cancel);
    if(state=="quarantined")return Archive(ticket,candidates.Length,cancel);attempted++;if(state!="absent")return new(state,ticket.Record.Generation,candidates.Length);
    try{var result=RecoverableGenerationRetirement.MoveToQuarantine(ticket,digest,cancel,flat:true);if(result.State=="quarantined"){var archived=Archive(ticket,candidates.Length,cancel);return archived.State=="archived"?new("quarantined",ticket.Record.Generation,archived.Pending):archived;}return new(result.State,ticket.Record.Generation,candidates.Length);}catch(IOException){/* Retained reader or changed authority: preserve and try the next candidate. */}
   }

   return new("deferred",Pending:candidates.Length);
  }catch(OperationCanceledException){return new("cancelled");}catch(Exception e){return new("deferred_"+e.GetType().Name);}
 }
 static Report Archive(RecoverableGenerationRetirement.Ticket ticket,int pending,CancellationToken cancel){try{bool changed=ProductGenerationOwnershipLedger.ArchiveQuarantined(ticket,cancel);return new(changed?"archived":"already_inactive",ticket.Record.Generation,changed?pending-1:pending);}catch(Exception){return new("quarantined_archive_pending",ticket.Record.Generation,pending);}}

}

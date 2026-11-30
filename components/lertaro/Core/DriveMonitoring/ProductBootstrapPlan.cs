using System.Buffers.Binary;
using System.Globalization;
using System.Text.Json;
using System.Text.Json.Serialization;
namespace Lertaro.Core.DriveMonitoring;
[JsonUnmappedMemberHandling(JsonUnmappedMemberHandling.Disallow)]
internal sealed record ProductBootstrapPlan(int Schema,string Intent,string Visibility,string SourceId,string Root,string VolumeGuid,uint Serial32,ulong Serial64,string RootId,string? RecordPath,string OutputPath,ulong OutputSerial64,string OutputId,string OutputNonce,long MemoryBudgetBytes,bool OwnedCommit=false,bool AllowVerifiedPrevious=false,[property:JsonIgnore(Condition=JsonIgnoreCondition.WhenWritingNull)]long? SnapshotWriteBudgetBytes=null,[property:JsonIgnore(Condition=JsonIgnoreCondition.WhenWritingNull)]long? VolumeFreeReserveBytes=null,[property:JsonIgnore(Condition=JsonIgnoreCondition.WhenWritingDefault)]bool CompoundCheckpointV2=false,[property:JsonIgnore(Condition=JsonIgnoreCondition.WhenWritingNull)]string? SelectedOutputParent=null,[property:JsonIgnore(Condition=JsonIgnoreCondition.WhenWritingNull)]ulong? SelectedOutputParentSerial64=null,[property:JsonIgnore(Condition=JsonIgnoreCondition.WhenWritingNull)]string? SelectedOutputParentId=null,[property:JsonIgnore(Condition=JsonIgnoreCondition.WhenWritingDefault)]bool OutputParentIsIndexContainer=false,[property:JsonIgnore(Condition=JsonIgnoreCondition.WhenWritingNull)]string? OutputParentNonce=null,[property:JsonIgnore(Condition=JsonIgnoreCondition.WhenWritingDefault)]bool AllowAggregateTelemetry=false) {
 internal ProductSourceLaunch Launch(string userHash){
 if(SelectedOutputParent!=null&&!OutputParentIsIndexContainer)throw new InvalidDataException("selected_output_container_required");
 ProductSnapshotBudget.Validate(SnapshotWriteBudgetBytes,VolumeFreeReserveBytes);
 if((Schema!=1&&Schema!=2&&Schema!=3)||Intent is not ("restore" or "build")||Visibility is not ("ordinary_visible" or "explicit_owner_metadata")||MemoryBudgetBytes<=0||!Guid.TryParseExact(SourceId,"N",out var id)||id==Guid.Empty||!Guid.TryParseExact(OutputNonce,"N",out var nonce)||nonce==Guid.Empty)throw new InvalidDataException("plan_invalid");
 if((Schema==3)!=CompoundCheckpointV2)throw new InvalidDataException("plan_compound_schema");
 if(CompoundCheckpointV2&&(Intent!="restore"||RecordPath==null))throw new InvalidDataException("compound_requires_existing_seed");
 if(CompoundCheckpointV2&&(SnapshotWriteBudgetBytes is not >0||VolumeFreeReserveBytes is not >=0))throw new InvalidDataException("compound_budget_required");
 bool ownedName=RecordPath!=null&&(StringComparer.OrdinalIgnoreCase.Equals(Path.GetFileName(RecordPath),ProductCommitNamespace.CommitName)||(CompoundCheckpointV2&&StringComparer.OrdinalIgnoreCase.Equals(Path.GetFileName(RecordPath),"current.compound.source.json")));
 if((Schema==1&&(OwnedCommit||AllowVerifiedPrevious))||(Schema==2&&!OwnedCommit)||(!OwnedCommit&&AllowVerifiedPrevious)||OwnedCommit&&(Intent!="restore"||!ownedName))throw new InvalidDataException("plan_authority_mode");
 if(!UInt128.TryParse(RootId,NumberStyles.None,CultureInfo.InvariantCulture,out var root)||root==0||!UInt128.TryParse(OutputId,NumberStyles.None,CultureInfo.InvariantCulture,out var output)||output==0)throw new InvalidDataException("plan_identity");
 if(ProductNamespace.LocalPath(Root)!=Root||Root.Length!=3||!VolumeGuid.StartsWith(@"\\?\Volume{")||!VolumeGuid.EndsWith(@"}\")||!Guid.TryParseExact(VolumeGuid[11..^2],"D",out _))throw new InvalidDataException("plan_source");
 ProductNamespace.LocalPath(OutputPath);if(RecordPath!=null)ProductNamespace.LocalPath(RecordPath);if(Intent=="restore"&&RecordPath==null)throw new InvalidDataException("restore_record_required");
 return new(RecordPath,Intent=="build",new(OutputPath,OutputSerial64,output,OutputNonce),MemoryBudgetBytes,new(SourceId,Root,VolumeGuid,Serial32,Serial64,root,userHash),OwnedCommit,AllowVerifiedPrevious,SnapshotWriteBudgetBytes,VolumeFreeReserveBytes,CompoundCheckpointV2,ProductSelectedOutput.Parse(SelectedOutputParent,SelectedOutputParentSerial64,SelectedOutputParentId,OutputPath,RecordPath,OutputParentIsIndexContainer,OutputParentNonce),AllowAggregateTelemetry);
 }
 internal static ProductBootstrapPlan Parse(byte[] body){
 using var doc=JsonDocument.Parse(body);if(doc.RootElement.ValueKind!=JsonValueKind.Object)throw new InvalidDataException("plan_invalid");var keys=new HashSet<string>(StringComparer.Ordinal);foreach(var field in doc.RootElement.EnumerateObject())if(!keys.Add(field.Name))throw new InvalidDataException("plan_duplicate");
 return JsonSerializer.Deserialize<ProductBootstrapPlan>(body)??throw new InvalidDataException("plan_invalid");
 }
 internal static async Task<byte[]> ReadFrame(Stream input,CancellationToken token,Action? authenticateHeader=null){var header=new byte[8];await input.ReadExactlyAsync(header,token);if(!header.AsSpan(0,4).SequenceEqual("LBP1"u8))throw new InvalidDataException("bootstrap_magic");authenticateHeader?.Invoke();int length=BinaryPrimitives.ReadInt32LittleEndian(header.AsSpan(4));if(length<2||length>65536)throw new InvalidDataException("bootstrap_size");var body=new byte[length];await input.ReadExactlyAsync(body,token);return body;}
}

using System.ComponentModel;
namespace Lertaro.Core.DriveMonitoring;
internal sealed class ProductSourceStartException : Exception {
 internal string Stage {get;}internal string Code {get;}internal int? OsCode {get;}
 internal ProductSourceStartException(string stage,string code,int? os):base(code){Stage=stage;Code=code;OsCode=os;}
 static readonly HashSet<string> SafeCodes=new(StringComparer.Ordinal){"output_lease_parent_required","output_lease_parent_changed","selected_output_container_required","selected_output_parent_invalid","selected_output_child_invalid","selected_output_parent_changed","selected_output_parent_filesystem","private_output_path","private_output_exists","private_output_unprotected","private_output_incomplete","snapshot_write_budget_exceeded","snapshot_volume_free_reserve","snapshot_budget_existing_output_unknown","snapshot_budget_unknown","snapshot_budget_policy_changed","snapshot_budget_source_changed","source_authorization_mismatch","snapshot_hash","snapshot_header_mismatch","snapshot_incomplete","source_identity_changed","source_record_invalid","source_record_large","whole_volume_source_required","output_equals_source","output_identity_changed","output_nonce","namespace_kind","local_path_required","ntfs_volume_data_size","volume_serial_mismatch","journal_response_size","journal_gap","scanner_failed","scanner_incomplete","memory_budget_required","memory_budget_exceeded","observer_unavailable","parent_retired","single_source_binding","output_owner_mismatch","output_user_unavailable","output_dacl_absent","output_acl_unsupported","output_acl_unproven","output_file_inheritance_unproven","private_localappdata_output_required"};
 internal static Exception Classify(string stage,Exception error)=>error switch {
 OperationCanceledException=>error,
 OutOfMemoryException=>new ProductSourceStartException(stage,"memory_allocation_failed",null),
 AggregateException a when a.Flatten().InnerExceptions.Count>0&&a.Flatten().InnerExceptions.All(e=>e is OutOfMemoryException)=>new ProductSourceStartException(stage,"memory_allocation_failed",null),
 ProductSourceStartException=>error,
 IndexV2.Delta.DeltaCheckpointPublication.JournalGapException gap=>new ProductSourceStartException(stage,gap.Reason,null),
 Win32Exception w=>new ProductSourceStartException(stage,"native_call_failed",w.NativeErrorCode),
 FileNotFoundException=>new ProductSourceStartException(stage,"input_missing",2),
 UnauthorizedAccessException=>new ProductSourceStartException(stage,"access_denied",5),
 InvalidDataException i when i.Message == ProductIndexStorage.LimitReached || SafeCodes.Contains(i.Message)=>new ProductSourceStartException(stage,i.Message,null),
 _=>new ProductSourceStartException(stage,"upstream_failure",null)};
}

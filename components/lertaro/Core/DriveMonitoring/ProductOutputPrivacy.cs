using System.Security.AccessControl;
using System.Security.Principal;
namespace Lertaro.Core.DriveMonitoring;
internal static class ProductOutputPrivacy {
 internal readonly record struct Grant(string Sid,bool Allow,FileSystemRights Rights);
 internal static void ValidateDacl(RawSecurityDescriptor descriptor){
 if((descriptor.ControlFlags&ControlFlags.DiscretionaryAclPresent)==0||descriptor.DiscretionaryAcl==null)throw new InvalidDataException("output_dacl_absent");
 bool fileInheritance=false;
 foreach(GenericAce ace in descriptor.DiscretionaryAcl){
 if(ace is not CommonAce common||common.IsCallback)throw new InvalidDataException("output_acl_unsupported");
 if(common.AceQualifier!=AceQualifier.AccessAllowed)continue;
 if(((uint)common.AccessMask&0xf0000000u)!=0)throw new InvalidDataException("output_acl_unproven");
 if((common.AceFlags&AceFlags.ObjectInherit)!=0){if((common.AceFlags&AceFlags.NoPropagateInherit)!=0)throw new InvalidDataException("output_acl_unproven");fileInheritance=true;}
 }
 if(!fileInheritance)throw new InvalidDataException("output_file_inheritance_unproven");
 }
 internal static void ValidateGrants(string owner,string current,IEnumerable<Grant> grants){
 if(owner!=current)throw new InvalidDataException("output_owner_mismatch");
 const FileSystemRights sensitive=FileSystemRights.ReadData|FileSystemRights.ReadExtendedAttributes|FileSystemRights.ReadAttributes|FileSystemRights.WriteData|FileSystemRights.AppendData|FileSystemRights.WriteExtendedAttributes|FileSystemRights.WriteAttributes|FileSystemRights.ChangePermissions|FileSystemRights.TakeOwnership|FileSystemRights.Delete|FileSystemRights.DeleteSubdirectoriesAndFiles;
 foreach(var grant in grants){if(!grant.Allow||(grant.Rights&sensitive)==0)continue;if(grant.Sid==current||grant.Sid=="S-1-5-18"||grant.Sid=="S-1-5-32-544"||grant.Sid=="S-1-3-0")continue;throw new InvalidDataException("output_acl_unproven");}
 }
 // Called while output namespace pins are held, inside authenticated ordinary writer.
 // Includes inherit-only rules deliberately: generated files must remain private too.
 // CreatorOwner resolves to the ordinary creator; all unknown grants are rejected, not called public.
 // No ACL is ever modified.
 internal static bool IsLocal(string path){var local=Path.GetFullPath(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData)).TrimEnd('\\')+"\\";return Path.GetFullPath(path).StartsWith(local,StringComparison.OrdinalIgnoreCase);}
 internal static void Require(string path){using var identity=WindowsIdentity.GetCurrent();var current=identity.User?.Value??throw new InvalidDataException("output_user_unavailable");var local=Path.GetFullPath(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData)).TrimEnd('\\')+"\\";var full=Path.GetFullPath(path);if(!IsLocal(full)&&!ProductSelectedOutput.Allows(full))throw new InvalidDataException("private_localappdata_output_required");RequireAcl(full);}
 internal static void RequireAcl(string full){using var identity=WindowsIdentity.GetCurrent();var current=identity.User?.Value??throw new InvalidDataException("output_user_unavailable");var security=new DirectoryInfo(full).GetAccessControl(AccessControlSections.Access|AccessControlSections.Owner);ValidateDacl(new RawSecurityDescriptor(security.GetSecurityDescriptorBinaryForm(),0));var owner=security.GetOwner(typeof(SecurityIdentifier)).Value;var grants=security.GetAccessRules(true,true,typeof(SecurityIdentifier)).OfType<FileSystemAccessRule>().Select(r=>new Grant(r.IdentityReference.Value,r.AccessControlType==AccessControlType.Allow,r.FileSystemRights));ValidateGrants(owner,current,grants);}
}

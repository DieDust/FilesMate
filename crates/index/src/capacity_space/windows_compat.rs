//! Pure compatibility checks for the Windows 64 KiB write-accounting policy.
//! This establishes supported geometry/attributes, not a physical reservation
//! or a bound on filesystem metadata, filters, snapshots or external writers.
use super::Error;
pub const ACCOUNTING_UNIT:u64=64*1024;
pub fn geometry(filesystem:&str,sectors_per_cluster:u32,bytes_per_sector:u32,volume_flags:u32)->Result<u64,Error>{
 if !filesystem.eq_ignore_ascii_case("NTFS"){return Err(Error::Invalid("capacity guard requires local NTFS; ReFS/COW and other filesystems are unsupported"))}
 if volume_flags&0x00008000!=0{return Err(Error::Invalid("compressed volume unsupported"))}
 if !(512..=65536).contains(&bytes_per_sector)||!bytes_per_sector.is_power_of_two()||!sectors_per_cluster.is_power_of_two(){return Err(Error::Invalid("unsupported or unavailable cluster geometry"))}
 let cluster=u64::from(sectors_per_cluster).checked_mul(u64::from(bytes_per_sector)).ok_or(Error::Overflow)?;
 if cluster>ACCOUNTING_UNIT||ACCOUNTING_UNIT%cluster!=0{return Err(Error::Invalid("cluster geometry does not fit 64 KiB accounting units"))}Ok(cluster)
}
pub fn attributes(attributes:u32,reparse_tag:u32,compression_format:u16)->Result<(),Error>{
 // Sparse, reparse/deduplicated/cloud-backed, compressed, offline, EFS,
 // integrity-stream and recall attributes require a different allocation model.
 const UNSUPPORTED:u32=0x200|0x400|0x800|0x1000|0x4000|0x8000|0x20000|0x40000|0x80000|0x100000|0x400000;
 if attributes&UNSUPPORTED!=0||reparse_tag!=0||compression_format!=0{return Err(Error::Invalid("sparse/compressed/reparse/encrypted/remote-managed allocation unsupported"))}Ok(())
}
#[cfg(test)]mod tests{
 use super::*;
 #[test]fn ordinary_4k_and_64k_ntfs_supported(){assert_eq!(geometry("NTFS",8,512,0x10).unwrap(),4096);assert_eq!(geometry("ntfs",16,4096,0).unwrap(),65536);}
 #[test]fn larger_clusters_and_invalid_geometry_fail_closed(){assert!(geometry("NTFS",32,4096,0).is_err());assert!(geometry("NTFS",0,4096,0).is_err());assert!(geometry("NTFS",3,4096,0).is_err());assert!(geometry("NTFS",8,520,0).is_err());}
 #[test]fn refs_and_other_filesystems_are_rejected(){for fs in ["ReFS","FAT32","exFAT",""]{assert!(geometry(fs,8,512,0).is_err());}}
 #[test]fn volume_compression_rejected_not_compression_capability(){assert!(geometry("NTFS",8,512,0x8000).is_err());assert!(geometry("NTFS",8,512,0x10).is_ok());}
 #[test]fn ordinary_file_and_directory_attributes_allowed(){assert!(attributes(0x80,0,0).is_ok());assert!(attributes(0x10|0x20,0,0).is_ok());}
 #[test]fn sparse_compressed_and_parent_inheritance_rejected(){for flag in [0x200,0x400,0x800,0x1000,0x4000,0x8000,0x400000]{assert!(attributes(flag,0,0).is_err());assert!(attributes(flag|0x10,0,0).is_err());}}
 #[test]fn handle_compression_or_tag_is_authoritative(){assert!(attributes(0x80,0,2).is_err());assert!(attributes(0x80,0x80000013,0).is_err());}
}

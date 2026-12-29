//! Only the named preview in an office package or a book's declared cover.
//! The existing ZIP reader enforces path, CRC, inflation and read budgets.
use super::*;
use crate::Pixels;
use fm_contracts::LocatedFile;

pub(crate) fn package_thumbnail(file: &LocatedFile, edge: u32, book: bool) -> io::Result<Pixels> {
    let mut input = fm_platform_windows::source_lease(&file.path, false)?;
    if fm_platform_windows::identity(&input)? != file.id {
        return Err(io::Error::other("Package identity changed"));
    }
    let bytes = cover(&mut input, book).map_err(|_| io::ErrorKind::InvalidData)?;
    if !bytes.starts_with(b"\xff\xd8\xff")
        && !bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        && !(bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"))
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    crate::decode_poster_scaled(&bytes, edge, false)
}

fn cover(input: &mut (impl Read + Seek), book: bool) -> Result<Vec<u8>> {
    let c = &Cancel::default();
    let mut archive = zip::Archive::new(input, c)?;
    let limit = 2 * 1024 * 1024;
    if !book {
        for name in [
            "docProps/thumbnail.jpeg",
            "docProps/thumbnail.png",
            "docProps/thumbnail.jpg",
            "Thumbnails/thumbnail.png",
        ] {
            if archive.contains(name) {
                return archive.read(name, limit, c);
            }
        }
        return Err(Error::Empty);
    }
    let book = package(&mut archive, c)?;
    let doc = xml(&book.manifest)?;
    let package = doc.root_element();
    if !package.has_tag_name((OPF, "package")) {
        return Err(Error::Invalid);
    }
    let id = child(package, OPF, "metadata")?
        .children()
        .find(|node| node.has_tag_name((OPF, "meta")) && node.attribute("name") == Some("cover"))
        .and_then(|node| node.attribute("content"))
        .filter(|v| !v.is_empty());
    let item = child(package, OPF, "manifest")?
        .children()
        .filter(|node| node.has_tag_name((OPF, "item")))
        .find(|node| {
            node.attribute("properties")
                .unwrap_or_default()
                .split_ascii_whitespace()
                .any(|p| p == "cover-image")
                || id.is_some_and(|v| node.attribute("id") == Some(v))
        })
        .ok_or(Error::Empty)?;
    if !matches!(
        item.attribute("media-type"),
        Some("image/jpeg" | "image/png" | "image/webp")
    ) {
        return Err(Error::Unsupported);
    }
    let path = resolve(&book.path, item.attribute("href").ok_or(Error::Invalid)?)?;
    if book.encrypted.contains(&path) {
        return Err(Error::Protected);
    }
    archive.read(&path, limit, c)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::office::tests::package_method;
    use std::io::Cursor;

    #[test]
    fn book_covers_must_be_declared_local_unprotected_entries() {
        fn book(property: &str, href: &str, protected: bool) -> Result<Vec<u8>> {
            let manifest = format!(
                r#"<package version="3.0" xmlns="{OPF}"><metadata>{}</metadata>
              <manifest><item id="id" media-type="image/jpeg" properties="{property}" href="{href}"/></manifest>
              </package>"#,
                if property.is_empty() {
                    r#"<meta name="cover" content="id"/>"#
                } else {
                    ""
                }
            );
            let container = format!(
                r#"<container xmlns="{CONTAINER}"><rootfiles><rootfile media-type="application/oebps-package+xml" full-path="OPS/book.opf"/></rootfiles></container>"#
            );
            let encryption =
                format!(r#"<root xmlns="{ENC}"><CipherReference URI="OPS/front.jpg"/></root>"#);
            let mut parts = vec![
                ("mimetype", "application/epub+zip"),
                ("META-INF/container.xml", container.as_str()),
                ("OPS/book.opf", manifest.as_str()),
                ("OPS/front.jpg", "front"),
                ("OPS/unrelated.jpg", "unused"),
            ];
            if protected {
                parts.push(("META-INF/encryption.xml", encryption.as_str()));
            }
            cover(&mut Cursor::new(package_method(&parts, true)), true)
        }
        for property in ["cover-image", ""] {
            assert_eq!(book(property, "front.jpg", false).unwrap(), b"front");
            assert!(book(property, "https://example.invalid/a", false).is_err());
            assert!(book(property, "../../front.jpg", false).is_err());
            assert!(matches!(
                book(property, "front.jpg", true),
                Err(Error::Protected)
            ));
        }
        assert!(book("nav", "front.jpg", false).is_err());
    }

    #[test]
    fn office_packages_only_use_the_explicit_thumbnail_and_validate_crc() {
        let mut data = package_method(
            &[
                ("media/image1.png", "not a thumbnail"),
                ("docProps/thumbnail.jpeg", "preview"),
            ],
            false,
        );
        assert_eq!(cover(&mut Cursor::new(&data), false).unwrap(), b"preview");
        let start = data.windows(7).position(|v| v == b"preview").unwrap();
        data[start] = 0;
        assert!(cover(&mut Cursor::new(&data), false).is_err());
        let other = package_method(&[("media/image1.png", "not a thumbnail")], true);
        assert!(cover(&mut Cursor::new(&other), false).is_err());
    }
}

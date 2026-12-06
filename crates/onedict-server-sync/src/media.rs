// Media transport glue derived from Anki 26.09.3.
// Copyright: Ankitects Pty Ltd and contributors
// License: GNU AGPL, version 3 or later.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anki::collection::Collection;
use anki::error::OrNotFound;
use anki::media::files::add_data_to_folder_uniquely;
use anki::services::MediaService;
use anki::sync::error::{HttpResult, OrHttpErr};
use anki::sync::media::MAX_INDIVIDUAL_MEDIA_FILE_SIZE;
use anki::sync::media::changes::MediaChange;
use anki::sync::media::database::server::ServerMediaDatabase;
use anki::sync::media::database::server::entry::upload::UploadedChangeResult;
use anki::sync::media::sanity::MediaSanityCheckResponse;
use anki::sync::media::upload::MediaUploadResponse;
use anki::sync::media::zip::{
    UploadedChange, UploadedChangeKind, unzip_and_validate_files, zip_files_for_download,
};
use anki::types::Usn;
use sha1::{Digest, Sha1};
use unicase::UniCase;
use unicode_normalization::UnicodeNormalization;

pub(super) struct MediaStore {
    folder: PathBuf,
    db: ServerMediaDatabase,
}

impl MediaStore {
    pub fn new(user_folder: &Path) -> HttpResult<Self> {
        let folder = user_folder.join("media");
        fs::create_dir_all(&folder).or_internal_err("create media folder")?;
        let db = ServerMediaDatabase::new(&user_folder.join("media.db"))
            .or_internal_err("open media database")?;
        Ok(Self { folder, db })
    }

    pub fn last_usn(&self) -> HttpResult<Usn> {
        self.db.last_usn().or_internal_err("media USN")
    }

    pub fn changes(&self, after: Usn) -> HttpResult<Vec<MediaChange>> {
        self.db
            .media_changes_chunk(after)
            .or_internal_err("media changes")
    }

    pub fn sanity_check(&self, client_count: u32) -> HttpResult<MediaSanityCheckResponse> {
        let count = self
            .db
            .nonempty_file_count()
            .or_internal_err("media count")?;
        Ok(if count == client_count {
            MediaSanityCheckResponse::Ok
        } else {
            MediaSanityCheckResponse::SanityCheckFailed
        })
    }

    pub fn process_upload(&mut self, zip: Vec<u8>) -> HttpResult<MediaUploadResponse> {
        let changes = unzip_and_validate_files(&zip).or_bad_request("invalid media upload")?;
        let mut processed = 0;
        let folder = &self.folder;
        let current_usn = self
            .db
            .with_transaction(|db, meta| {
                for change in changes {
                    match db.register_uploaded_change(meta, change)? {
                        UploadedChangeResult::Added { filename, data, .. }
                        | UploadedChangeResult::Replaced { filename, data, .. } => {
                            fs::write(folder.join(filename), data)?
                        }
                        UploadedChangeResult::Removed { filename, .. } => {
                            match fs::remove_file(folder.join(filename)) {
                                Ok(()) => (),
                                Err(error) if error.kind() == ErrorKind::NotFound => (),
                                Err(error) => return Err(error.into()),
                            }
                        }
                        UploadedChangeResult::FileIdentical { .. }
                        | UploadedChangeResult::FileAlreadyDeleted { .. } => (),
                    }
                    processed += 1;
                }
                Ok(())
            })
            .or_internal_err("register media changes")?;
        Ok(MediaUploadResponse {
            processed,
            current_usn,
        })
    }

    pub fn download(&mut self, files: Vec<String>) -> HttpResult<Vec<u8>> {
        let entries = self.db.get_entries_for_download(&files)?;
        let mut data = Vec::new();
        for entry in entries {
            match fs::read(self.folder.join(&entry.nfc_filename)) {
                Ok(bytes) => data.push((entry.nfc_filename, bytes)),
                Err(error) if error.kind() == ErrorKind::NotFound => {
                    self.db
                        .forget_missing_file(&entry)
                        .or_internal_err("forget missing media")?;
                    return None.or_conflict("requested media file is missing");
                }
                Err(error) => return Err(error).or_internal_err("read media file"),
            }
        }
        zip_files_for_download(data).or_internal_err("encode media download")
    }

    pub fn add_file(&mut self, filename: String, data: Vec<u8>) -> HttpResult<String> {
        // Reject unsupported payloads before the collision helper writes them.
        // These are the same size constraints used by Anki's ZIP validator.
        if data.is_empty() || data.len() > MAX_INDIVIDUAL_MEDIA_FILE_SIZE {
            return None.or_bad_request("media file is empty or exceeds Anki's size limit");
        }
        let digest: [u8; 20] = Sha1::digest(&data).into();
        let filename = add_data_to_folder_uniquely(&self.folder, &filename, &data, digest)
            .or_bad_request("add media file")?
            .into_owned();
        // The official collision helper has already written the file. Register
        // its change directly, without a ZIP round trip or a second file write.
        self.db
            .with_transaction(|db, meta| {
                db.register_uploaded_change(meta, UploadedChange {
                    nfc_filename: filename.clone(),
                    kind: UploadedChangeKind::AddOrReplace {
                        nonempty_data: data,
                        sha1: digest.to_vec(),
                    },
                })?;
                Ok(())
            })
            .or_internal_err("register media upload")?;
        Ok(filename)
    }

    pub fn read_file(&self, filename: String) -> HttpResult<Vec<u8>> {
        let entry = OrHttpErr::or_not_found(
            self.db
                .get_nonempty_entry(&filename)
                .or_internal_err("find media entry")?,
            "media not found",
        )?;
        fs::read(self.folder.join(entry.nfc_filename)).or_not_found("media file not found")
    }

    pub fn check(
        &self,
        col: &mut Collection,
    ) -> anki::error::Result<anki_proto::media::CheckMediaResponse> {
        // Public service traits expose the same filename parser used by Anki's
        // checker, without opening its separate client media database.
        let sensitive = anki_io::is_case_sensitive(&self.folder);
        let mut refs: BTreeMap<Filename, BTreeSet<i64>> = BTreeMap::new();
        for id in col.search_notes_unordered("")? {
            let note = OrNotFound::or_not_found(col.storage.get_note(id)?, id)?;
            let ntid = note.notetype_id;
            let notetype = OrNotFound::or_not_found(col.get_notetype(ntid)?, ntid)?;
            for field in note.fields() {
                let files = MediaService::extract_media_files(col, anki_proto::generic::String {
                    val: field.clone(),
                })?;
                for name in files.vals {
                    if !is_embedded_or_remote(&name) {
                        refs.entry(Filename::new(&name, sensitive))
                            .or_default()
                            .insert(id.0);
                    }
                }
                let expanded = anki::cloze::expand_clozes_to_reveal_latex(field);
                for latex in anki::latex::extract_latex(&expanded, notetype.config.latex_svg).1 {
                    refs.entry(Filename::new(&latex.fname, sensitive))
                        .or_default()
                        .insert(id.0);
                }
            }
        }
        let mut unused = Vec::new();
        for entry in fs::read_dir(&self.folder)? {
            let entry = entry?;
            if entry.file_type()?.is_file() {
                let name: String = entry.file_name().to_string_lossy().nfc().collect();
                let referenced = refs.remove(&Filename::new(&name, sensitive)).is_some();
                if !referenced && !name.starts_with('_') {
                    unused.push(name);
                }
            }
        }
        unused.sort();
        let mut missing = Vec::new();
        let mut notes = BTreeSet::new();
        for (name, ids) in refs {
            missing.push(name.as_str().to_owned());
            notes.extend(ids);
        }
        Ok(anki_proto::media::CheckMediaResponse {
            unused,
            missing,
            missing_media_notes: notes.into_iter().collect(),
            ..Default::default()
        })
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Filename {
    Sensitive(String),
    Insensitive(UniCase<String>),
}

impl Filename {
    fn new(name: &str, sensitive: bool) -> Self {
        let name = name.nfc().collect();
        if sensitive {
            Self::Sensitive(name)
        } else {
            Self::Insensitive(UniCase::new(name))
        }
    }

    fn as_str(&self) -> &str {
        match self {
            Self::Sensitive(name) => name,
            Self::Insensitive(name) => name.as_ref(),
        }
    }
}

fn is_embedded_or_remote(name: &str) -> bool {
    ["http://", "https://", "data:image/"].iter().any(|prefix| {
        name.get(..prefix.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rest_uploads_preserve_files_and_only_register_changes() {
        let data = tempfile::tempdir().unwrap();
        let mut media = MediaStore::new(data.path()).unwrap();
        assert!(media.add_file("empty.mp3".into(), Vec::new()).is_err());
        assert!(!data.path().join("media/empty.mp3").exists());
        assert_eq!(media.db.nonempty_file_count().unwrap(), 0);

        let first = media
            .add_file("word.mp3".into(), b"first".to_vec())
            .unwrap();
        let usn = media.last_usn().unwrap();
        let duplicate = media
            .add_file("word.mp3".into(), b"first".to_vec())
            .unwrap();
        assert_eq!(duplicate, first);
        assert_eq!(media.last_usn().unwrap(), usn);

        let second = media
            .add_file("word.mp3".into(), b"second".to_vec())
            .unwrap();
        assert_ne!(second, first);
        assert!(media.last_usn().unwrap() > usn);
        assert_eq!(media.read_file(first).unwrap(), b"first");
        assert_eq!(media.read_file(second).unwrap(), b"second");
        assert_eq!(media.db.nonempty_file_count().unwrap(), 2);
    }
}

use serde::{Deserialize, Serialize};

/// An identity never grants access. Resolve files through the user's folder catalog.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum NoteRef {
    Document {
        id: i64,
    },
    File {
        #[serde(rename = "folderId")]
        folder_id: String,
        path: String,
    },
}

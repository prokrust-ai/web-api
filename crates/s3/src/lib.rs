//! S3 endpoint, key scope and workload identity checks for artifact readers.

pub mod aws_diagnostic;
pub mod aws_identity;
mod aws_identity_provider;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt;
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct S3Error {
    pub kind: ErrorKind,
    pub message: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ErrorKind {
    Invalid,
    OutsideRoot,
    Missing,
    Precondition,
    Transient,
    IdentityCollision,
}

impl S3Error {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }
}

impl fmt::Display for S3Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for S3Error {}

fn invalid(message: impl Into<String>) -> S3Error {
    S3Error::new(ErrorKind::Invalid, message)
}

fn canonical_prefix(value: &str) -> Result<String, S3Error> {
    let value = value.trim_matches('/');
    if value.is_empty() {
        return Ok(String::new());
    }
    if value
        .split('/')
        .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err(invalid(
            "S3 prefix contains an empty, dot, or dot-dot segment",
        ));
    }
    Ok(format!("{value}/"))
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(transparent)]
pub struct EndpointOrigin(String);

impl EndpointOrigin {
    pub fn parse(value: &str) -> Result<Self, S3Error> {
        let (scheme, rest) = value
            .split_once("://")
            .ok_or_else(|| invalid("endpoint must be an http(s) origin"))?;
        let scheme = scheme.to_ascii_lowercase();
        if scheme != "http" && scheme != "https" {
            return Err(invalid("endpoint scheme must be http or https"));
        }
        if rest.is_empty() || rest.contains(['/', '?', '#', '@']) {
            return Err(invalid(
                "endpoint must contain only scheme, host, and optional port",
            ));
        }
        let mut authority = rest.to_ascii_lowercase();
        if (scheme == "http" && authority.ends_with(":80"))
            || (scheme == "https" && authority.ends_with(":443"))
        {
            authority.truncate(authority.rfind(':').expect("default port has colon"));
        }
        if authority.is_empty() || authority.starts_with('.') || authority.ends_with('.') {
            return Err(invalid("endpoint host is invalid"));
        }
        Ok(Self(format!("{scheme}://{authority}")))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for EndpointOrigin {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct S3Uri {
    pub bucket: String,
    pub key: String,
}

impl S3Uri {
    pub fn parse(value: &str) -> Result<Self, S3Error> {
        let rest = value
            .strip_prefix("s3://")
            .ok_or_else(|| invalid("S3 URI must start with s3://"))?;
        let (bucket, key) = rest.split_once('/').unwrap_or((rest, ""));
        if bucket.is_empty()
            || bucket.bytes().any(|byte| {
                !(byte.is_ascii_lowercase()
                    || byte.is_ascii_digit()
                    || byte == b'.'
                    || byte == b'-')
            })
        {
            return Err(invalid("S3 bucket is not canonical"));
        }
        if key.starts_with('/') || key.split('/').any(|part| part == "." || part == "..") {
            return Err(invalid("S3 key is not canonical"));
        }
        Ok(Self {
            bucket: bucket.into(),
            key: key.into(),
        })
    }

    pub fn join(&self, suffix: &str) -> Result<Self, S3Error> {
        if suffix.starts_with('/') || suffix.split('/').any(|part| part == "." || part == "..") {
            return Err(invalid("S3 suffix is not relative and canonical"));
        }
        let key = if self.key.is_empty() {
            suffix.into()
        } else if self.key.ends_with('/') {
            format!("{}{suffix}", self.key)
        } else {
            format!("{}/{suffix}", self.key)
        };
        Ok(Self {
            bucket: self.bucket.clone(),
            key,
        })
    }
}

impl fmt::Display for S3Uri {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "s3://{}/{}", self.bucket, self.key)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageRoot {
    pub endpoint: EndpointOrigin,
    pub bucket: String,
    pub prefix: String,
}

impl StorageRoot {
    pub fn new(endpoint: &str, bucket: &str, prefix: &str) -> Result<Self, S3Error> {
        let uri = S3Uri::parse(&format!("s3://{bucket}/"))?;
        Ok(Self {
            endpoint: EndpointOrigin::parse(endpoint)?,
            bucket: uri.bucket,
            prefix: canonical_prefix(prefix)?,
        })
    }

    pub fn uri(&self) -> S3Uri {
        S3Uri {
            bucket: self.bucket.clone(),
            key: self.prefix.clone(),
        }
    }

    pub fn contains(&self, uri: &S3Uri) -> bool {
        uri.bucket == self.bucket && uri.key.starts_with(&self.prefix)
    }

    pub fn require_contains(&self, uri: &S3Uri) -> Result<(), S3Error> {
        if self.contains(uri) {
            Ok(())
        } else {
            Err(S3Error::new(
                ErrorKind::OutsideRoot,
                format!("{uri} is outside admitted root {}", self.uri()),
            ))
        }
    }

    pub fn overlaps(&self, other: &Self) -> bool {
        self.endpoint == other.endpoint
            && self.bucket == other.bucket
            && (self.prefix.starts_with(&other.prefix) || other.prefix.starts_with(&self.prefix))
    }
}
pub fn sha256(bytes: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

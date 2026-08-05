use std::collections::{BTreeMap, BTreeSet};

use ed25519_dalek::{Signature, VerifyingKey};
use prost::Message;
use sha2::{Digest, Sha256};

use super::generated::{
    SignedUpdateManifest, TargetArch, TargetOs, UpdateArtifactIdentity, UpdateChannel,
    UpdateManifest,
};

const SIGNATURE_DOMAIN: &[u8] = b"AXIS-UPDATE-MANIFEST-V1";
const MAX_MANIFEST_BYTES: usize = 16_384;
const MAX_METADATA_BYTES: usize = 4_096;
const MAX_KEY_ID_BYTES: usize = 128;
const MAX_VERSION_BYTES: usize = 128;
const MAX_BUILD_ID_BYTES: usize = 256;
const MAX_TARGET_BYTES: usize = 256;
const MAX_ARTIFACT_BYTES: usize = 256 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct UpdateManifestPolicy<'a> {
    pub now_unix_seconds: u64,
    pub expected_channel: UpdateChannel,
    pub target_triple: &'a str,
    pub target_os: TargetOs,
    pub target_arch: TargetArch,
    pub protocol_major: u32,
    pub protocol_minor: u32,
    /// The durable high-water mark for `expected_channel`.
    pub highest_activated_sequence: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConfiguredUpdateManifestKeyState {
    Owned { admitted_at_sequence: u64 },
    Candidate { admissible_at_sequence: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfiguredUpdateManifestKeyPolicy {
    pub key_id: String,
    pub verifying_key: [u8; 32],
    pub channel: UpdateChannel,
    pub initial_state: ConfiguredUpdateManifestKeyState,
    pub retire_at_sequence: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateManifestKeyState {
    Owned {
        admitted_at_sequence: u64,
        pending_retirement_sequence: Option<u64>,
    },
    Retired {
        admitted_at_sequence: u64,
        retired_after_sequence: u64,
    },
    Candidate {
        admissible_at_sequence: u64,
    },
}

#[derive(Clone, Debug)]
pub struct UpdateManifestKeyPolicy {
    pub key_id: String,
    pub verifying_key: [u8; 32],
    pub channel: UpdateChannel,
    pub state: UpdateManifestKeyState,
}

#[derive(Debug, PartialEq, Eq)]
pub enum UpdateManifestVerificationError {
    NoConfiguredKeys,
    InvalidStructure,
    NonCanonicalManifest,
    PolicyMismatch,
    WrongTarget,
    ArtifactMismatch,
    Rollback,
    InvalidSignature,
    NoAdmittedManifestSignature,
    MissingRotationCountersignature,
}

struct AdmittedKey {
    key: VerifyingKey,
    channel: UpdateChannel,
    state: UpdateManifestKeyState,
}

impl AdmittedKey {
    fn is_eligible(&self, channel: UpdateChannel, sequence: u64) -> bool {
        if self.channel != channel {
            return false;
        }
        match self.state {
            UpdateManifestKeyState::Owned {
                admitted_at_sequence,
                ..
            } => sequence >= admitted_at_sequence,
            UpdateManifestKeyState::Retired {
                admitted_at_sequence,
                retired_after_sequence,
            } => sequence >= admitted_at_sequence && sequence <= retired_after_sequence,
            UpdateManifestKeyState::Candidate {
                admissible_at_sequence,
            } => sequence == admissible_at_sequence,
        }
    }

    fn is_owned_countersigner(&self, channel: UpdateChannel, sequence: u64) -> bool {
        if self.channel != channel {
            return false;
        }
        matches!(
            self.state,
            UpdateManifestKeyState::Owned {
                admitted_at_sequence, ..
            } if admitted_at_sequence < sequence
        ) || matches!(
            self.state,
            UpdateManifestKeyState::Retired {
                admitted_at_sequence,
                retired_after_sequence,
            } if admitted_at_sequence < sequence && sequence <= retired_after_sequence
        )
    }
}

pub struct UpdateManifestVerifier {
    keys: BTreeMap<String, AdmittedKey>,
}

impl UpdateManifestVerifier {
    pub(crate) fn has_configured_keys(&self) -> bool {
        !self.keys.is_empty()
    }

    pub fn from_key_policies(
        policies: impl IntoIterator<Item = UpdateManifestKeyPolicy>,
    ) -> Result<Self, UpdateManifestVerificationError> {
        let mut keys = BTreeMap::new();
        for policy in policies {
            let valid_state = match &policy.state {
                UpdateManifestKeyState::Owned {
                    admitted_at_sequence,
                    pending_retirement_sequence,
                } => {
                    *admitted_at_sequence != 0
                        && pending_retirement_sequence
                            .is_none_or(|sequence| sequence >= *admitted_at_sequence)
                }
                UpdateManifestKeyState::Retired {
                    admitted_at_sequence,
                    retired_after_sequence,
                } => *admitted_at_sequence != 0 && *retired_after_sequence >= *admitted_at_sequence,
                UpdateManifestKeyState::Candidate {
                    admissible_at_sequence,
                } => *admissible_at_sequence != 0,
            };
            if !valid_key_id(&policy.key_id)
                || policy.channel == UpdateChannel::Unspecified
                || !valid_state
                || keys
                    .insert(
                        policy.key_id,
                        AdmittedKey {
                            key: VerifyingKey::from_bytes(&policy.verifying_key)
                                .map_err(|_| UpdateManifestVerificationError::InvalidStructure)?,
                            channel: policy.channel,
                            state: policy.state,
                        },
                    )
                    .is_some()
            {
                return Err(UpdateManifestVerificationError::InvalidStructure);
            }
        }
        Ok(Self { keys })
    }

    #[cfg(test)]
    pub fn new(
        keys: impl IntoIterator<Item = (String, [u8; 32])>,
    ) -> Result<Self, UpdateManifestVerificationError> {
        Self::from_key_policies(keys.into_iter().map(|(key_id, verifying_key)| {
            UpdateManifestKeyPolicy {
                key_id,
                verifying_key,
                channel: UpdateChannel::Stable,
                state: UpdateManifestKeyState::Owned {
                    admitted_at_sequence: 1,
                    pending_retirement_sequence: None,
                },
            }
        }))
    }

    #[cfg(test)]
    pub fn verify(
        &self,
        signed: &SignedUpdateManifest,
        object_id: &str,
        artifact: &[u8],
        policy: &UpdateManifestPolicy<'_>,
    ) -> Result<UpdateArtifactIdentity, UpdateManifestVerificationError> {
        self.verify_metadata(
            signed,
            object_id,
            artifact.len() as u64,
            Sha256::digest(artifact).as_slice(),
            policy,
        )
    }

    pub fn verify_metadata(
        &self,
        signed: &SignedUpdateManifest,
        object_id: &str,
        artifact_size: u64,
        artifact_sha256: &[u8],
        policy: &UpdateManifestPolicy<'_>,
    ) -> Result<UpdateArtifactIdentity, UpdateManifestVerificationError> {
        if self.keys.is_empty() {
            return Err(UpdateManifestVerificationError::NoConfiguredKeys);
        }
        if signed.manifest_protobuf.is_empty()
            || signed.manifest_protobuf.len() > MAX_MANIFEST_BYTES
            || !(1..=2).contains(&signed.signatures.len())
            || !valid_object_id(object_id)
            || artifact_size == 0
            || artifact_size > MAX_ARTIFACT_BYTES as u64
            || artifact_sha256.len() != 32
        {
            return Err(UpdateManifestVerificationError::InvalidStructure);
        }

        let manifest = UpdateManifest::decode(signed.manifest_protobuf.as_slice())
            .map_err(|_| UpdateManifestVerificationError::InvalidStructure)?;
        if manifest.encode_to_vec() != signed.manifest_protobuf {
            return Err(UpdateManifestVerificationError::NonCanonicalManifest);
        }
        validate_manifest_structure(&manifest)?;
        validate_policy(&manifest, policy)?;

        let sequence = manifest.anti_rollback_sequence;
        let message = signature_message(&signed.manifest_protobuf)?;
        let mut seen = BTreeSet::new();
        let mut verified = Vec::new();
        for entry in &signed.signatures {
            if !valid_key_id(&entry.key_id)
                || !seen.insert(entry.key_id.as_str())
                || entry.signature.len() != 64
            {
                return Err(UpdateManifestVerificationError::InvalidStructure);
            }
            let Some(policy_key) = self.keys.get(&entry.key_id) else {
                continue;
            };
            if !policy_key.is_eligible(policy.expected_channel, sequence) {
                return Err(UpdateManifestVerificationError::NoAdmittedManifestSignature);
            }
            let signature = Signature::from_slice(&entry.signature)
                .map_err(|_| UpdateManifestVerificationError::InvalidSignature)?;
            policy_key
                .key
                .verify_strict(&message, &signature)
                .map_err(|_| UpdateManifestVerificationError::InvalidSignature)?;
            verified.push(entry.key_id.clone());
        }

        let Some(manifest_key) = self.keys.get(&manifest.key_id) else {
            return Err(UpdateManifestVerificationError::NoAdmittedManifestSignature);
        };
        if !manifest_key.is_eligible(policy.expected_channel, sequence)
            || !verified.iter().any(|key_id| key_id == &manifest.key_id)
        {
            return Err(UpdateManifestVerificationError::NoAdmittedManifestSignature);
        }
        // A Candidate is not durable authority yet, so its admission release must
        // overlap an already-OWNED key. Reconstructed Owned state is itself the
        // durable proof that the admission release reached OWNED; replaying that
        // exact sequence must not require the old signature again.
        let needs_countersignature =
            matches!(manifest_key.state, UpdateManifestKeyState::Candidate { .. });
        if needs_countersignature
            && !verified.iter().any(|key_id| {
                key_id != &manifest.key_id
                    && self.keys.get(key_id).is_some_and(|key| {
                        key.is_owned_countersigner(policy.expected_channel, sequence)
                    })
            })
        {
            return Err(UpdateManifestVerificationError::MissingRotationCountersignature);
        }

        // Authenticate the manifest before comparing attacker-controlled artifact metadata.
        if manifest.size != artifact_size || manifest.sha256.as_slice() != artifact_sha256 {
            return Err(UpdateManifestVerificationError::ArtifactMismatch);
        }

        Ok(UpdateArtifactIdentity {
            object_id: object_id.into(),
            manifest_sha256: Sha256::digest(&signed.manifest_protobuf).to_vec(),
            artifact_sha256: manifest.sha256.clone(),
            anti_rollback_sequence: sequence,
            channel: manifest.channel,
            version: manifest.version,
            verified_key_ids: verified,
        })
    }
}

pub(crate) fn configured_update_manifest_verifier(
    policies: &[ConfiguredUpdateManifestKeyPolicy],
) -> Result<UpdateManifestVerifier, UpdateManifestVerificationError> {
    if policies.iter().any(|policy| {
        let admitted = match policy.initial_state {
            ConfiguredUpdateManifestKeyState::Owned {
                admitted_at_sequence,
            } => admitted_at_sequence,
            ConfiguredUpdateManifestKeyState::Candidate {
                admissible_at_sequence,
            } => admissible_at_sequence,
        };
        policy
            .retire_at_sequence
            .is_some_and(|retirement| retirement <= admitted)
    }) {
        return Err(UpdateManifestVerificationError::InvalidStructure);
    }
    UpdateManifestVerifier::from_key_policies(policies.iter().map(|configured| {
        UpdateManifestKeyPolicy {
            key_id: configured.key_id.clone(),
            verifying_key: configured.verifying_key,
            channel: configured.channel,
            state: match configured.initial_state {
                ConfiguredUpdateManifestKeyState::Owned {
                    admitted_at_sequence,
                } => UpdateManifestKeyState::Owned {
                    admitted_at_sequence,
                    pending_retirement_sequence: configured.retire_at_sequence,
                },
                ConfiguredUpdateManifestKeyState::Candidate {
                    admissible_at_sequence,
                } => UpdateManifestKeyState::Candidate {
                    admissible_at_sequence,
                },
            },
        }
    }))
}

/// Fail closed until release configuration supplies explicit public key policy records.
pub fn production_update_key_policies() -> Vec<ConfiguredUpdateManifestKeyPolicy> {
    Vec::new()
}

pub fn production_update_manifest_verifier() -> UpdateManifestVerifier {
    configured_update_manifest_verifier(&production_update_key_policies())
        .expect("production update key policies must be structurally valid")
}

fn signature_message(manifest: &[u8]) -> Result<Vec<u8>, UpdateManifestVerificationError> {
    let length = u32::try_from(manifest.len())
        .map_err(|_| UpdateManifestVerificationError::InvalidStructure)?;
    let mut message = Vec::with_capacity(SIGNATURE_DOMAIN.len() + 5 + manifest.len());
    message.extend_from_slice(SIGNATURE_DOMAIN);
    message.push(0);
    message.extend_from_slice(&length.to_be_bytes());
    message.extend_from_slice(manifest);
    Ok(message)
}

fn valid_ascii_token(value: &str, max: usize, punctuation: &[u8]) -> bool {
    !value.is_empty()
        && value.len() <= max
        && value
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || punctuation.contains(&byte))
}

fn valid_key_id(value: &str) -> bool {
    valid_ascii_token(value, MAX_KEY_ID_BYTES, b"._-:")
}

fn valid_object_id(value: &str) -> bool {
    valid_ascii_token(value, MAX_METADATA_BYTES, b"._-:")
}

fn valid_version(value: &str) -> bool {
    valid_ascii_token(value, MAX_VERSION_BYTES, b".+-")
}

fn valid_build_id(value: &str) -> bool {
    valid_ascii_token(value, MAX_BUILD_ID_BYTES, b"._+-")
}

fn valid_target(value: &str) -> bool {
    valid_ascii_token(value, MAX_TARGET_BYTES, b"._+-")
}

fn validate_manifest_structure(
    manifest: &UpdateManifest,
) -> Result<(), UpdateManifestVerificationError> {
    if manifest.format_version != 1
        || !valid_key_id(&manifest.key_id)
        || !valid_version(&manifest.version)
        || !valid_build_id(&manifest.build_id)
        || !valid_target(&manifest.target_triple)
        || UpdateChannel::try_from(manifest.channel).is_err()
        || TargetOs::try_from(manifest.target_os).is_err()
        || TargetArch::try_from(manifest.target_arch).is_err()
        || manifest.channel == UpdateChannel::Unspecified as i32
        || manifest.target_os == TargetOs::Unspecified as i32
        || manifest.target_arch == TargetArch::Unspecified as i32
        || manifest.protocol_major_min == 0
        || manifest.protocol_major_max < manifest.protocol_major_min
        || manifest.size == 0
        || manifest.size > MAX_ARTIFACT_BYTES as u64
        || manifest.sha256.len() != 32
        || manifest.sha256.iter().all(|byte| *byte == 0)
        || manifest.created_unix_seconds == 0
        || manifest.expires_unix_seconds <= manifest.created_unix_seconds
        || manifest.anti_rollback_sequence == 0
    {
        return Err(UpdateManifestVerificationError::InvalidStructure);
    }
    Ok(())
}

fn validate_policy(
    manifest: &UpdateManifest,
    policy: &UpdateManifestPolicy<'_>,
) -> Result<(), UpdateManifestVerificationError> {
    if policy.expected_channel == UpdateChannel::Unspecified
        || policy.target_os == TargetOs::Unspecified
        || policy.target_arch == TargetArch::Unspecified
        || !valid_target(policy.target_triple)
        || policy.protocol_major == 0
    {
        return Err(UpdateManifestVerificationError::PolicyMismatch);
    }
    if manifest.target_triple != policy.target_triple
        || manifest.target_os != policy.target_os as i32
        || manifest.target_arch != policy.target_arch as i32
    {
        return Err(UpdateManifestVerificationError::WrongTarget);
    }
    if manifest.channel != policy.expected_channel as i32
        || policy.now_unix_seconds < manifest.created_unix_seconds
        || policy.now_unix_seconds >= manifest.expires_unix_seconds
        || policy.protocol_major < manifest.protocol_major_min
        || policy.protocol_major > manifest.protocol_major_max
        || policy.protocol_minor > manifest.protocol_minor_max
    {
        return Err(UpdateManifestVerificationError::PolicyMismatch);
    }
    let next = policy
        .highest_activated_sequence
        .checked_add(1)
        .ok_or(UpdateManifestVerificationError::Rollback)?;
    if manifest.anti_rollback_sequence < next {
        return Err(UpdateManifestVerificationError::Rollback);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use ed25519_dalek::{Signer, SigningKey};

    use super::*;

    const ARTIFACT: &[u8] = b"axis-update-artifact";
    const KEY_A: [u8; 32] = [7; 32];
    const KEY_B: [u8; 32] = [9; 32];

    fn manifest(key_id: &str) -> UpdateManifest {
        UpdateManifest {
            format_version: 1,
            key_id: key_id.into(),
            channel: UpdateChannel::Stable as i32,
            version: "0.8.28+preview.1".into(),
            build_id: "build-28_linux.x86_64".into(),
            protocol_major_min: 1,
            protocol_major_max: 1,
            protocol_minor_max: 2,
            target_triple: "x86_64-unknown-linux-gnu".into(),
            size: ARTIFACT.len() as u64,
            sha256: Sha256::digest(ARTIFACT).to_vec(),
            created_unix_seconds: 100,
            expires_unix_seconds: 200,
            anti_rollback_sequence: 11,
            target_os: TargetOs::Linux as i32,
            target_arch: TargetArch::X8664 as i32,
        }
    }

    fn policy() -> UpdateManifestPolicy<'static> {
        UpdateManifestPolicy {
            now_unix_seconds: 150,
            expected_channel: UpdateChannel::Stable,
            target_triple: "x86_64-unknown-linux-gnu",
            target_os: TargetOs::Linux,
            target_arch: TargetArch::X8664,
            protocol_major: 1,
            protocol_minor: 2,
            highest_activated_sequence: 10,
        }
    }

    fn signer(id: &str, key: [u8; 32], bytes: &[u8]) -> super::super::generated::UpdateSignature {
        let key = SigningKey::from_bytes(&key);
        super::super::generated::UpdateSignature {
            key_id: id.into(),
            signature: key
                .sign(&signature_message(bytes).unwrap())
                .to_bytes()
                .to_vec(),
        }
    }

    fn signed(manifest: &UpdateManifest, signers: &[(&str, [u8; 32])]) -> SignedUpdateManifest {
        let bytes = manifest.encode_to_vec();
        SignedUpdateManifest {
            signatures: signers
                .iter()
                .map(|(id, key)| signer(id, *key, &bytes))
                .collect(),
            manifest_protobuf: bytes,
        }
    }

    fn key_policy(
        id: &str,
        key: [u8; 32],
        admitted_at_sequence: u64,
        retired_after_sequence: Option<u64>,
    ) -> UpdateManifestKeyPolicy {
        UpdateManifestKeyPolicy {
            key_id: id.into(),
            verifying_key: SigningKey::from_bytes(&key).verifying_key().to_bytes(),
            channel: UpdateChannel::Stable,
            state: match retired_after_sequence {
                Some(retired_after_sequence) => UpdateManifestKeyState::Retired {
                    admitted_at_sequence,
                    retired_after_sequence,
                },
                None => UpdateManifestKeyState::Owned {
                    admitted_at_sequence,
                    pending_retirement_sequence: None,
                },
            },
        }
    }

    fn candidate_policy(
        id: &str,
        key: [u8; 32],
        admissible_at_sequence: u64,
    ) -> UpdateManifestKeyPolicy {
        UpdateManifestKeyPolicy {
            key_id: id.into(),
            verifying_key: SigningKey::from_bytes(&key).verifying_key().to_bytes(),
            channel: UpdateChannel::Stable,
            state: UpdateManifestKeyState::Candidate {
                admissible_at_sequence,
            },
        }
    }

    fn verifier(keys: &[(&str, [u8; 32])]) -> UpdateManifestVerifier {
        UpdateManifestVerifier::new(keys.iter().map(|(id, key)| {
            (
                (*id).into(),
                SigningKey::from_bytes(key).verifying_key().to_bytes(),
            )
        }))
        .unwrap()
    }

    fn policy_verifier(policies: Vec<UpdateManifestKeyPolicy>) -> UpdateManifestVerifier {
        UpdateManifestVerifier::from_key_policies(policies).unwrap()
    }

    #[test]
    fn known_answer_verifies_exact_domain_and_builds_identity() {
        let signed = signed(&manifest("a"), &[("a", KEY_A)]);
        let identity = verifier(&[("a", KEY_A)])
            .verify(&signed, "object-28", ARTIFACT, &policy())
            .unwrap();
        assert_eq!(identity.object_id, "object-28");
        assert_eq!(identity.verified_key_ids, ["a"]);
        assert_eq!(
            identity.manifest_sha256,
            Sha256::digest(&signed.manifest_protobuf).as_slice()
        );

        let mut wrong_domain = signed.clone();
        wrong_domain.signatures[0].signature = SigningKey::from_bytes(&KEY_A)
            .sign(&wrong_domain.manifest_protobuf)
            .to_bytes()
            .to_vec();
        assert_eq!(
            verifier(&[("a", KEY_A)]).verify(&wrong_domain, "object", ARTIFACT, &policy()),
            Err(UpdateManifestVerificationError::InvalidSignature)
        );
    }

    #[test]
    fn rejects_noncanonical_and_duplicate_signature_ids() {
        let valid = signed(&manifest("a"), &[("a", KEY_A)]);
        let mut noncanonical = valid.clone();
        noncanonical
            .manifest_protobuf
            .extend_from_slice(&[0x80, 0x01, 0x00]);
        assert_eq!(
            verifier(&[("a", KEY_A)]).verify(&noncanonical, "object", ARTIFACT, &policy()),
            Err(UpdateManifestVerificationError::NonCanonicalManifest)
        );

        let mut duplicate = valid.clone();
        duplicate.signatures.push(duplicate.signatures[0].clone());
        assert_eq!(
            verifier(&[("a", KEY_A)]).verify(&duplicate, "object", ARTIFACT, &policy()),
            Err(UpdateManifestVerificationError::InvalidStructure)
        );
    }

    #[test]
    fn key_admission_rotation_and_retirement_are_effective_input_only() {
        let policies = || {
            vec![
                key_policy("a", KEY_A, 1, Some(12)),
                key_policy("b", KEY_B, 11, None),
            ]
        };

        let mut before = manifest("b");
        before.anti_rollback_sequence = 10;
        let mut before_policy = policy();
        before_policy.highest_activated_sequence = 9;
        assert_eq!(
            policy_verifier(policies()).verify(
                &signed(&before, &[("b", KEY_B)]),
                "object",
                ARTIFACT,
                &before_policy
            ),
            Err(UpdateManifestVerificationError::NoAdmittedManifestSignature)
        );

        let overlap = signed(&manifest("b"), &[("a", KEY_A), ("b", KEY_B)]);
        assert!(policy_verifier(policies())
            .verify(&overlap, "object", ARTIFACT, &policy())
            .is_ok());
        assert!(policy_verifier(policies())
            .verify(
                &signed(&manifest("b"), &[("b", KEY_B)]),
                "object",
                ARTIFACT,
                &policy()
            )
            .is_ok());

        let mut ceiling = manifest("a");
        ceiling.anti_rollback_sequence = 12;
        let mut ceiling_policy = policy();
        ceiling_policy.highest_activated_sequence = 11;
        assert!(policy_verifier(policies())
            .verify(
                &signed(&ceiling, &[("a", KEY_A)]),
                "object",
                ARTIFACT,
                &ceiling_policy
            )
            .is_ok());

        let mut retired = ceiling;
        retired.anti_rollback_sequence = 13;
        let mut retired_policy = policy();
        retired_policy.highest_activated_sequence = 12;
        assert_eq!(
            policy_verifier(policies()).verify(
                &signed(&retired, &[("a", KEY_A)]),
                "object",
                ARTIFACT,
                &retired_policy
            ),
            Err(UpdateManifestVerificationError::NoAdmittedManifestSignature)
        );
    }

    #[test]
    fn candidate_is_eligible_only_for_its_countersigned_admission_release() {
        let candidate_verifier = || {
            policy_verifier(vec![
                key_policy("a", KEY_A, 1, None),
                candidate_policy("b", KEY_B, 11),
            ])
        };

        let mut before = manifest("b");
        before.anti_rollback_sequence = 10;
        let mut before_policy = policy();
        before_policy.highest_activated_sequence = 9;
        assert_eq!(
            candidate_verifier().verify(
                &signed(&before, &[("a", KEY_A), ("b", KEY_B)]),
                "object",
                ARTIFACT,
                &before_policy,
            ),
            Err(UpdateManifestVerificationError::NoAdmittedManifestSignature)
        );

        assert!(candidate_verifier()
            .verify(
                &signed(&manifest("b"), &[("a", KEY_A), ("b", KEY_B)]),
                "object",
                ARTIFACT,
                &policy(),
            )
            .is_ok());
        assert_eq!(
            candidate_verifier().verify(
                &signed(&manifest("b"), &[("b", KEY_B)]),
                "object",
                ARTIFACT,
                &policy(),
            ),
            Err(UpdateManifestVerificationError::MissingRotationCountersignature)
        );

        let mut after = manifest("b");
        after.anti_rollback_sequence = 12;
        let mut after_policy = policy();
        after_policy.highest_activated_sequence = 11;
        assert_eq!(
            candidate_verifier().verify(
                &signed(&after, &[("a", KEY_A), ("b", KEY_B)]),
                "object",
                ARTIFACT,
                &after_policy,
            ),
            Err(UpdateManifestVerificationError::NoAdmittedManifestSignature)
        );
        assert!(policy_verifier(vec![
            key_policy("a", KEY_A, 1, None),
            key_policy("b", KEY_B, 11, None),
        ])
        .verify(
            &signed(&after, &[("b", KEY_B)]),
            "object",
            ARTIFACT,
            &after_policy,
        )
        .is_ok());

        let mut old_key_release = manifest("a");
        old_key_release.anti_rollback_sequence = 12;
        assert!(candidate_verifier()
            .verify(
                &signed(&old_key_release, &[("a", KEY_A)]),
                "object",
                ARTIFACT,
                &after_policy,
            )
            .is_ok());
    }

    #[test]
    fn rejects_bad_identifiers_and_invalid_policy_inputs() {
        for bad in ["", " key", "key ", "key\n", "key\0", "white space", "é"] {
            let mut bad_manifest = manifest("a");
            bad_manifest.build_id = bad.into();
            assert_eq!(
                verifier(&[("a", KEY_A)]).verify(
                    &signed(&bad_manifest, &[("a", KEY_A)]),
                    "object",
                    ARTIFACT,
                    &policy()
                ),
                Err(UpdateManifestVerificationError::InvalidStructure)
            );
        }
        let valid = signed(&manifest("a"), &[("a", KEY_A)]);
        for bad_object in [" ", " object", "object\n", "object\0"] {
            assert_eq!(
                verifier(&[("a", KEY_A)]).verify(&valid, bad_object, ARTIFACT, &policy()),
                Err(UpdateManifestVerificationError::InvalidStructure)
            );
        }

        let mut invalid = policy();
        invalid.expected_channel = UpdateChannel::Unspecified;
        assert_eq!(
            verifier(&[("a", KEY_A)]).verify(&valid, "object", ARTIFACT, &invalid),
            Err(UpdateManifestVerificationError::PolicyMismatch)
        );
        invalid = policy();
        invalid.protocol_major = 0;
        assert_eq!(
            verifier(&[("a", KEY_A)]).verify(&valid, "object", ARTIFACT, &invalid),
            Err(UpdateManifestVerificationError::PolicyMismatch)
        );
        invalid = policy();
        invalid.target_triple = " x86_64-unknown-linux-gnu";
        assert_eq!(
            verifier(&[("a", KEY_A)]).verify(&valid, "object", ARTIFACT, &invalid),
            Err(UpdateManifestVerificationError::PolicyMismatch)
        );

        let mut wrong_protocol = manifest("a");
        wrong_protocol.protocol_major_min = 2;
        wrong_protocol.protocol_major_max = 2;
        assert_eq!(
            verifier(&[("a", KEY_A)]).verify(
                &signed(&wrong_protocol, &[("a", KEY_A)]),
                "object",
                ARTIFACT,
                &policy(),
            ),
            Err(UpdateManifestVerificationError::PolicyMismatch)
        );
    }

    #[test]
    fn target_triple_os_and_arch_mismatches_are_attributable() {
        for mutate in 0..3 {
            let mut wrong = manifest("a");
            match mutate {
                0 => wrong.target_triple = "aarch64-unknown-linux-gnu".into(),
                1 => wrong.target_os = TargetOs::Macos as i32,
                _ => wrong.target_arch = TargetArch::Aarch64 as i32,
            }
            assert_eq!(
                verifier(&[("a", KEY_A)]).verify(
                    &signed(&wrong, &[("a", KEY_A)]),
                    "object",
                    ARTIFACT,
                    &policy(),
                ),
                Err(UpdateManifestVerificationError::WrongTarget)
            );
        }
    }

    #[test]
    fn rollback_high_water_mark_is_bound_to_verified_channel() {
        let mut preview = manifest("a");
        preview.channel = UpdateChannel::Preview as i32;
        let signed = signed(&preview, &[("a", KEY_A)]);
        assert_eq!(
            verifier(&[("a", KEY_A)]).verify(&signed, "object", ARTIFACT, &policy()),
            Err(UpdateManifestVerificationError::PolicyMismatch)
        );

        let mut preview_policy = policy();
        preview_policy.expected_channel = UpdateChannel::Preview;
        let preview_verifier = policy_verifier(vec![UpdateManifestKeyPolicy {
            key_id: "a".into(),
            verifying_key: SigningKey::from_bytes(&KEY_A).verifying_key().to_bytes(),
            channel: UpdateChannel::Preview,
            state: UpdateManifestKeyState::Owned {
                admitted_at_sequence: 1,
                pending_retirement_sequence: None,
            },
        }]);
        assert!(preview_verifier
            .verify(&signed, "object", ARTIFACT, &preview_policy)
            .is_ok());
    }

    #[test]
    fn authenticates_signature_before_artifact_comparison() {
        let valid = signed(&manifest("a"), &[("a", KEY_A)]);
        let mut bad_signature = valid.clone();
        bad_signature.signatures[0].signature[0] ^= 1;
        assert_eq!(
            verifier(&[("a", KEY_A)]).verify(&bad_signature, "object", b"wrong", &policy()),
            Err(UpdateManifestVerificationError::InvalidSignature)
        );
        assert_eq!(
            verifier(&[("a", KEY_A)]).verify(&valid, "object", b"wrong", &policy()),
            Err(UpdateManifestVerificationError::ArtifactMismatch)
        );
    }

    #[test]
    fn protocol_minor_zero_uses_canonical_proto3_omission() {
        let mut zero = manifest("a");
        zero.protocol_minor_max = 0;
        let mut zero_policy = policy();
        zero_policy.protocol_minor = 0;
        assert!(verifier(&[("a", KEY_A)])
            .verify(
                &signed(&zero, &[("a", KEY_A)]),
                "object",
                ARTIFACT,
                &zero_policy
            )
            .is_ok());
    }

    #[test]
    fn metadata_verification_matches_test_byte_wrapper() {
        let signed = signed(&manifest("a"), &[("a", KEY_A)]);
        let verifier = verifier(&[("a", KEY_A)]);
        assert_eq!(
            verifier.verify(&signed, "object", ARTIFACT, &policy()),
            verifier.verify_metadata(
                &signed,
                "object",
                ARTIFACT.len() as u64,
                Sha256::digest(ARTIFACT).as_slice(),
                &policy(),
            )
        );
    }

    #[test]
    fn configured_policy_rejects_impossible_retirement() {
        let invalid = ConfiguredUpdateManifestKeyPolicy {
            key_id: "release".into(),
            verifying_key: SigningKey::from_bytes(&KEY_A).verifying_key().to_bytes(),
            channel: UpdateChannel::Stable,
            initial_state: ConfiguredUpdateManifestKeyState::Owned {
                admitted_at_sequence: 11,
            },
            retire_at_sequence: Some(11),
        };
        assert!(matches!(
            configured_update_manifest_verifier(&[invalid]),
            Err(UpdateManifestVerificationError::InvalidStructure)
        ));
    }

    #[test]
    fn empty_production_allowlist_fails_closed() {
        let signed = signed(&manifest("a"), &[("a", KEY_A)]);
        assert_eq!(
            production_update_manifest_verifier().verify(&signed, "object", ARTIFACT, &policy()),
            Err(UpdateManifestVerificationError::NoConfiguredKeys)
        );
    }
}

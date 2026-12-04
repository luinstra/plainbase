macro_rules! uuid_id {
    ($id:ident, $error:ident, v7($parse:path, $check:path)) => {
        $crate::uuid_id::uuid_id!(@common $id, $error, NotValid, [&]);

        impl $id {
            /// Parses canonical lowercase UUIDv7 text with the RFC variant.
            pub fn of(text: &str) -> Option<Self> {
                $parse(text).map(|uuid| Self { uuid })
            }

            /// Wraps a UUID after checking its version and variant.
            pub fn from_uuid(uuid: uuid::Uuid) -> Result<Self, $error> {
                let text = uuid.to_string();
                if !$check(&text) {
                    return Err($error::NotCanonicalV7(text));
                }
                Ok(Self { uuid })
            }
        }
    };
    ($id:ident, $error:ident) => {
        $crate::uuid_id::uuid_id!(@common $id, $error, InvalidUuid, []);

        impl $id {
            /// Parses UUID text, or returns `None` when it is not recognizable.
            pub fn of(text: &str) -> Option<Self> {
                $crate::compat::uuid_parse_or_null(text).map(Self::of_uuid)
            }

            /// Wraps an already-constructed UUID without restricting its version.
            pub fn of_uuid(uuid: uuid::Uuid) -> Self {
                Self { uuid }
            }

            /// Decodes the 16-byte big-endian at-rest UUID form.
            pub fn from_byte_array(bytes: &[u8]) -> Result<Self, $error> {
                $crate::compat::uuid_from_byte_array(bytes)
                    .map(Self::of_uuid)
                    .map_err($error::WrongByteCount)
            }

            /// The 16 raw bytes in big-endian UUID order.
            pub fn to_byte_array(self) -> [u8; 16] {
                *self.uuid.as_bytes()
            }
        }
    };
    (@common $id:ident, $error:ident, $invalid:ident, [$($borrow:tt)*]) => {
        impl $id {
            /// Like [`Self::of`] but returns an error on invalid input.
            pub fn require(text: &str) -> Result<Self, $error> {
                Self::of(text).ok_or_else(|| $error::$invalid(text.to_owned()))
            }

            /// The underlying UUID.
            pub fn uuid($($borrow)* self) -> uuid::Uuid {
                self.uuid
            }

            /// The canonical lowercase hyphenated UUID text.
            pub fn value($($borrow)* self) -> String {
                self.uuid.to_string()
            }

            /// Borrows the underlying UUID without allocating text.
            pub fn as_uuid(&self) -> &uuid::Uuid {
                &self.uuid
            }
        }

        impl std::fmt::Display for $id {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                std::fmt::Display::fmt(&self.uuid, f)
            }
        }
    };
}

pub(crate) use uuid_id;

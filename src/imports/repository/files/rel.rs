pub(super) fn concat_two(first: &str, second: &str) -> String {
    let mut joined = String::with_capacity(first.len() + second.len());
    joined.push_str(first);
    joined.push_str(second);
    joined
}

pub(super) enum RelMode {
    SameRoot,
    SubRoot(String),
    ParentRoot {
        current_sub: String,
        current_sub_slash: String,
        root_slash: String,
    },
    Other(String),
}

impl RelMode {
    pub(super) fn new(resolved_root: &str, current: &str) -> Self {
        if resolved_root == current {
            return Self::SameRoot;
        }
        let prefix = concat_two(current.trim_end_matches('/'), "/");
        if let Some(sub) = resolved_root.strip_prefix(&prefix) {
            return Self::SubRoot(concat_two(sub, "/"));
        }
        let root_slash = concat_two(resolved_root, "/");
        if let Some(sub) = current.strip_prefix(&root_slash) {
            return Self::ParentRoot {
                current_sub: sub.to_string(),
                current_sub_slash: concat_two(sub, "/"),
                root_slash,
            };
        }
        Self::Other(root_slash)
    }

    pub(super) fn format(&self, name: &str) -> String {
        match self {
            Self::SameRoot => name.to_string(),
            Self::SubRoot(prefix) | Self::Other(prefix) => concat_two(prefix, name),
            Self::ParentRoot {
                current_sub,
                current_sub_slash,
                root_slash,
            } => {
                if name == current_sub {
                    String::from(".")
                } else if let Some(rest) = name.strip_prefix(current_sub_slash.as_str()) {
                    rest.to_string()
                } else {
                    concat_two(root_slash, name)
                }
            }
        }
    }
}

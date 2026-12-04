use std::collections::{HashMap, HashSet, VecDeque};

use ristretto_classfile::ClassFile;

use crate::error::BuildError;

#[derive(Clone)]
struct ClassNode {
    super_name: Option<String>,
    interfaces: Vec<String>,
}

/// Hierarchical type information collected from classfiles.
///
/// The native patcher uses this to answer subclass and common-superclass
/// questions while recomputing stack-map frames. Types that are not present
/// are treated as unrelated.
#[derive(Clone, Default)]
pub struct ClassHierarchy {
    classes: HashMap<String, ClassNode>,
}

impl ClassHierarchy {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Parse `bytes` and add its hierarchy information.
    pub fn insert(&mut self, bytes: &[u8]) -> Result<(), BuildError> {
        let class = ClassFile::from_bytes(bytes)?;
        self.insert_class(&class)
    }

    /// Add hierarchy information from an already parsed classfile.
    pub fn insert_class(&mut self, class: &ClassFile<'_>) -> Result<(), BuildError> {
        let name = class.class_name()?.to_string();
        let super_name = if class.super_class == 0 {
            None
        } else {
            Some(
                class
                    .constant_pool
                    .try_get_class(class.super_class)?
                    .to_string(),
            )
        };
        let interfaces = class
            .interfaces
            .iter()
            .map(|index| Ok(class.constant_pool.try_get_class(*index)?.to_string()))
            .collect::<ristretto_classfile::Result<Vec<_>>>()?;
        self.classes.insert(
            name,
            ClassNode {
                super_name,
                interfaces,
            },
        );
        Ok(())
    }

    /// Add hierarchy information from names without parsing a classfile.
    ///
    /// This is used to merge metadata observed by the JVM hook into the
    /// hierarchy used for stack-map frame recomputation.
    pub fn insert_parts(
        &mut self,
        name: impl Into<String>,
        super_name: Option<String>,
        interfaces: impl IntoIterator<Item = String>,
    ) {
        self.classes.insert(
            name.into(),
            ClassNode {
                super_name,
                interfaces: interfaces.into_iter().collect(),
            },
        );
    }

    /// Return whether hierarchy information for `name` is known.
    #[must_use]
    pub fn contains(&self, name: &str) -> bool {
        self.classes.contains_key(name)
    }

    /// Return whether `subclass` is the same as or derives from `superclass`.
    #[must_use]
    pub fn is_subclass(&self, subclass: &str, superclass: &str) -> bool {
        if subclass == superclass || superclass == "java/lang/Object" {
            return true;
        }

        let mut visited = HashSet::new();
        let mut queue = VecDeque::from([subclass]);
        while let Some(name) = queue.pop_front() {
            if name == superclass {
                return true;
            }
            if !visited.insert(name) {
                continue;
            }
            let Some(node) = self.classes.get(name) else {
                continue;
            };
            if let Some(super_name) = &node.super_name {
                queue.push_back(super_name);
            }
            queue.extend(node.interfaces.iter().map(String::as_str));
        }
        false
    }

    /// Find the nearest shared superclass known to this hierarchy.
    #[must_use]
    pub fn common_superclass(&self, left: &str, right: &str) -> String {
        if left == right {
            return left.to_string();
        }
        for candidate in self.ancestors(left) {
            if self.is_subclass(right, &candidate) {
                return candidate;
            }
        }
        "java/lang/Object".to_string()
    }

    fn ancestors(&self, name: &str) -> Vec<String> {
        let mut ancestors = Vec::new();
        let mut visited = HashSet::new();
        let mut current = Some(name.to_string());
        while let Some(name) = current {
            if !visited.insert(name.clone()) {
                break;
            }
            current = self
                .classes
                .get(&name)
                .and_then(|node| node.super_name.clone());
            ancestors.push(name);
        }
        ancestors
    }
}

#[cfg(test)]
mod tests {
    use super::ClassHierarchy;
    use crate::ClassBuilder;

    #[test]
    fn resolves_indirect_superclasses_and_interfaces() {
        let mut hierarchy = ClassHierarchy::new();
        hierarchy
            .insert(
                &ClassBuilder::new("example/Base")
                    .interface("example/Feature")
                    .build()
                    .expect("base class should build"),
            )
            .expect("base class should parse");
        hierarchy
            .insert(
                &ClassBuilder::new("example/Child")
                    .super_class("example/Base")
                    .build()
                    .expect("child class should build"),
            )
            .expect("child class should parse");

        assert!(hierarchy.is_subclass("example/Child", "example/Base"));
        assert!(hierarchy.is_subclass("example/Child", "example/Feature"));
        assert_eq!(
            hierarchy.common_superclass("example/Child", "example/Base"),
            "example/Base"
        );
        assert_eq!(
            hierarchy.common_superclass("example/Child", "java/lang/String"),
            "java/lang/Object"
        );
    }

    #[test]
    fn accepts_observed_hierarchy_parts() {
        let mut hierarchy = ClassHierarchy::new();
        hierarchy.insert_parts(
            "example/Child",
            Some("example/Base".to_string()),
            ["example/Feature".to_string()],
        );
        hierarchy.insert_parts("example/Base", None::<String>, Vec::new());

        assert!(hierarchy.contains("example/Child"));
        assert!(hierarchy.is_subclass("example/Child", "example/Base"));
        assert!(hierarchy.is_subclass("example/Child", "example/Feature"));
        assert_eq!(
            hierarchy.common_superclass("example/Child", "example/Base"),
            "example/Base"
        );
    }
}

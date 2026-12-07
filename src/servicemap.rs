//! Reads a Symfony container XML dump into its services - port of rector-symfony's ServiceMapFactory and ServiceMap.

use std::collections::HashMap;
use std::path::Path;

/// One tag attribute besides its name, in XML order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attribute {
    pub name: String,
    pub value: String,
}

/// A service tag, `<tag name="form.type" alias="vich_image"/>`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tag {
    pub name: String,
    pub data: Vec<Attribute>,
}

/// One container service; an alias carries the class of its target.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Service {
    pub id: String,
    pub class: String,
    pub alias: String,
    /// False only for `public="false"`.
    pub public: bool,
    pub tags: Vec<Tag>,
}

impl Service {
    /// The service's first tag of the name.
    pub fn tag(&self, name: &str) -> Option<&Tag> {
        self.tags.iter().find(|tag| tag.name == name)
    }
}

/// The services by id, in container order.
#[derive(Debug, Default)]
pub struct ServiceMap {
    services: HashMap<String, Service>,
    ids: Vec<String>,
}

impl ServiceMap {
    /// Parses the container XML at path.
    pub fn load(path: &Path) -> Result<ServiceMap, String> {
        let content = std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
        ServiceMap::parse(&content)
            .map_err(|error| format!("container \"{}\" cannot be parsed: {error}", path.display()))
    }

    /// Parses container XML.
    pub fn parse(content: &str) -> Result<ServiceMap, String> {
        let mut service_map = ServiceMap::default();
        let mut aliases = Vec::new();
        for definition in xml::services(content)? {
            let Some(service) = new_service(definition) else {
                continue;
            };
            if service.alias.is_empty() {
                service_map.set(service);
            } else {
                aliases.push(service);
            }
        }
        // an alias resolves to its target's class, and only when the target is known
        for alias in aliases {
            let Some(target) = service_map.services.get(&alias.alias) else {
                continue;
            };
            let class = target.class.clone();
            service_map.set(Service {
                id: alias.id,
                class,
                alias: alias.alias,
                public: alias.public,
                tags: Vec::new(),
            });
        }
        Ok(service_map)
    }

    fn set(&mut self, service: Service) {
        if !self.services.contains_key(&service.id) {
            self.ids.push(service.id.clone());
        }
        self.services.insert(service.id.clone(), service);
    }

    /// The class of the service with the id, alias included.
    pub fn service_class(&self, id: &str) -> Option<&str> {
        self.services
            .get(id)
            .map(|service| service.class.as_str())
            .filter(|class| !class.is_empty())
    }

    /// The service with the id, alias included.
    pub fn service(&self, id: &str) -> Option<&Service> {
        self.services.get(id)
    }

    /// Every service, alias included, in container order.
    pub fn services(&self) -> Vec<&Service> {
        self.ids.iter().filter_map(|id| self.services.get(id)).collect()
    }

    /// The services carrying a tag of the name, in container order.
    pub fn services_by_tag(&self, name: &str) -> Vec<&Service> {
        self.services()
            .into_iter()
            .filter(|service| service.tag(name).is_some())
            .collect()
    }
}

/// Reads a service definition, skipping one with no id or one tagged container.excluded.
fn new_service(definition: xml::Element) -> Option<Service> {
    let mut service = Service {
        public: true,
        ..Service::default()
    };
    let mut has_id = false;
    for (name, value) in definition.attributes {
        match name.as_str() {
            "id" => {
                has_id = true;
                service.id = value.strip_prefix('.').unwrap_or(&value).to_string();
            }
            "class" => service.class = value,
            "alias" => service.alias = value,
            "public" => service.public = value != "false",
            _ => {}
        }
    }
    if !has_id {
        return None;
    }
    for definition_tag in definition.children {
        let mut tag = Tag {
            name: definition_tag.text.trim().to_string(),
            data: Vec::new(),
        };
        for (name, value) in definition_tag.attributes {
            if name == "name" {
                tag.name = value;
            } else {
                tag.data.push(Attribute { name, value });
            }
        }
        if tag.name == "container.excluded" {
            return None;
        }
        service.tags.push(tag);
    }
    Some(service)
}

/// The little of XML a container dump needs: elements, attributes, text, entities, comments and CDATA.
mod xml {
    /// A `<service>` element with its `<tag>` children, attribute names without their namespace prefix.
    pub struct Element {
        pub attributes: Vec<(String, String)>,
        pub children: Vec<Element>,
        pub text: String,
    }

    /// The `<service>` elements of every `<services>` element under the root, with their `<tag>` children. Like Go's
    /// xml.Unmarshal, reading stops at the end of the root element.
    pub fn services(content: &str) -> Result<Vec<Element>, String> {
        let mut reader = Reader { content, position: 0 };
        let mut stack: Vec<String> = Vec::new();
        let mut services: Vec<Element> = Vec::new();
        let mut root_seen = false;
        while let Some(event) = reader.next()? {
            match event {
                Event::Start(name, attributes, self_closing) => {
                    root_seen = true;
                    stack.push(name);
                    let path: Vec<&str> = stack.iter().map(String::as_str).collect();
                    match path.as_slice() {
                        [_, "services", "service"] => services.push(Element {
                            attributes,
                            children: Vec::new(),
                            text: String::new(),
                        }),
                        [_, "services", "service", "tag"] => {
                            if let Some(service) = services.last_mut() {
                                service.children.push(Element {
                                    attributes,
                                    children: Vec::new(),
                                    text: String::new(),
                                });
                            }
                        }
                        _ => {}
                    }
                    if self_closing {
                        stack.pop();
                    }
                }
                Event::End(name) => {
                    if stack.pop().as_deref() != Some(name.as_str()) {
                        return Err(format!("unexpected end element </{name}>"));
                    }
                }
                Event::Text(text) => {
                    let path: Vec<&str> = stack.iter().map(String::as_str).collect();
                    if let [_, "services", "service", "tag"] = path.as_slice()
                        && let Some(tag) = services.last_mut().and_then(|service| service.children.last_mut())
                    {
                        tag.text.push_str(&text);
                    }
                }
            }
            if root_seen && stack.is_empty() {
                return Ok(services);
            }
        }
        if !stack.is_empty() {
            return Err("unexpected end of the document".to_string());
        }
        if !root_seen {
            return Err("no root element".to_string());
        }
        Ok(services)
    }

    enum Event {
        /// An element's local name, its attributes by local name, and whether it closes itself.
        Start(String, Vec<(String, String)>, bool),
        End(String),
        Text(String),
    }

    struct Reader<'s> {
        content: &'s str,
        position: usize,
    }

    impl Reader<'_> {
        fn rest(&self) -> &str {
            &self.content[self.position..]
        }

        /// Skips past the end marker, failing when it is missing.
        fn skip_past(&mut self, end: &str) -> Result<String, String> {
            let Some(found) = self.rest().find(end) else {
                return Err(format!("missing {end}"));
            };
            let skipped = self.rest()[..found].to_string();
            self.position += found + end.len();
            Ok(skipped)
        }

        fn next(&mut self) -> Result<Option<Event>, String> {
            let rest = self.rest();
            if rest.is_empty() {
                return Ok(None);
            }
            if !rest.starts_with('<') {
                let end = rest.find('<').unwrap_or(rest.len());
                let text = decode(&rest[..end])?;
                self.position += end;
                return Ok(Some(Event::Text(text)));
            }
            if rest.starts_with("<!--") {
                self.position += 4;
                self.skip_past("-->")?;
                return self.next();
            }
            if rest.starts_with("<![CDATA[") {
                self.position += 9;
                return self.skip_past("]]>").map(|text| Some(Event::Text(text)));
            }
            if rest.starts_with("<?") || rest.starts_with("<!") {
                self.position += 2;
                self.skip_past(">")?;
                return self.next();
            }
            if let Some(after) = rest.strip_prefix("</") {
                let end = after.find('>').ok_or("unclosed end element")?;
                let name = local_name(after[..end].trim());
                self.position += 2 + end + 1;
                return Ok(Some(Event::End(name)));
            }
            self.position += 1;
            let name = self.read_name()?;
            let mut attributes = Vec::new();
            loop {
                self.skip_whitespace();
                let rest = self.rest();
                if rest.starts_with("/>") {
                    self.position += 2;
                    return Ok(Some(Event::Start(local_name(&name), attributes, true)));
                }
                if rest.starts_with('>') {
                    self.position += 1;
                    return Ok(Some(Event::Start(local_name(&name), attributes, false)));
                }
                let attribute = self.read_name()?;
                self.skip_whitespace();
                if !self.rest().starts_with('=') {
                    return Err(format!("attribute {attribute} has no value"));
                }
                self.position += 1;
                self.skip_whitespace();
                let quote = match self.rest().chars().next() {
                    Some(quote @ ('"' | '\'')) => quote,
                    _ => return Err(format!("attribute {attribute} is not quoted")),
                };
                self.position += 1;
                let raw = self.skip_past(if quote == '"' { "\"" } else { "'" })?;
                attributes.push((local_name(&attribute), decode(&raw)?));
            }
        }

        fn skip_whitespace(&mut self) {
            let rest = self.rest();
            self.position += rest.len() - rest.trim_start().len();
        }

        fn read_name(&mut self) -> Result<String, String> {
            let rest = self.rest();
            let end = rest
                .find(|character: char| character.is_whitespace() || matches!(character, '=' | '>' | '/'))
                .unwrap_or(rest.len());
            if end == 0 {
                return Err("expected a name".to_string());
            }
            let name = rest[..end].to_string();
            self.position += end;
            Ok(name)
        }
    }

    /// The name without its namespace prefix.
    fn local_name(name: &str) -> String {
        name.rsplit_once(':').map_or(name, |(_, local)| local).to_string()
    }

    /// Replaces the predefined and numeric entities.
    fn decode(raw: &str) -> Result<String, String> {
        let mut decoded = String::with_capacity(raw.len());
        let mut rest = raw;
        while let Some(start) = rest.find('&') {
            decoded.push_str(&rest[..start]);
            let after = &rest[start + 1..];
            let end = after.find(';').ok_or("unterminated entity")?;
            let entity = &after[..end];
            let character = match entity {
                "lt" => '<',
                "gt" => '>',
                "amp" => '&',
                "apos" => '\'',
                "quot" => '"',
                _ => {
                    let code = if let Some(hex) = entity.strip_prefix("#x") {
                        u32::from_str_radix(hex, 16).ok()
                    } else if let Some(decimal) = entity.strip_prefix('#') {
                        decimal.parse().ok()
                    } else {
                        None
                    };
                    code.and_then(char::from_u32)
                        .ok_or_else(|| format!("invalid entity &{entity};"))?
                }
            };
            decoded.push(character);
            rest = &after[end + 1..];
        }
        decoded.push_str(rest);
        Ok(decoded)
    }
}

#[cfg(test)]
mod tests {
    use super::{Attribute, ServiceMap};

    const CONTAINER_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<container xmlns="http://symfony.com/schema/dic/services">
    <services>
        <service id="stdClass" class="stdClass"></service>
        <service id="some_service" alias="stdClass"></service>
        <service id="missing_alias" alias="nowhere"></service>
        <service id=".hidden" class="App\Hidden" public="false"></service>
        <service id="excluded" class="App\Excluded">
            <tag name="container.excluded"/>
        </service>
        <service id="image_type" class="App\ImageType">
            <tag name="form.type" alias="image"/>
        </service>
        <service id="App\Handler">
            <tag name="kernel.reset"/>
            <tag name="messenger.message_handler" priority="10" from_transport="async"/>
        </service>
    </services>
</container>"#;

    fn load_service_map(test: &str) -> ServiceMap {
        let path = std::env::temp_dir().join(format!("rustor-servicemap-{}-{test}.xml", std::process::id()));
        std::fs::write(&path, CONTAINER_XML).expect("write the container");
        let service_map = ServiceMap::load(&path);
        let _ = std::fs::remove_file(&path);
        service_map.expect("load the container")
    }

    #[test]
    fn service_class() {
        let service_map = load_service_map("service_class");
        let cases: &[(&str, Option<&str>)] = &[
            ("stdClass", Some("stdClass")),
            ("some_service", Some("stdClass")),
            ("hidden", Some("App\\Hidden")),
            ("missing_alias", None),
            ("excluded", None),
            ("App\\Handler", None),
            ("unknown", None),
        ];
        for (id, expected) in cases {
            assert_eq!(service_map.service_class(id), *expected, "{id}");
        }
    }

    #[test]
    fn services_by_tag() {
        let service_map = load_service_map("services_by_tag");
        let handlers = service_map.services_by_tag("messenger.message_handler");
        assert_eq!(handlers.len(), 1);
        assert_eq!(handlers[0].id, "App\\Handler");
        let tag = handlers[0].tag("messenger.message_handler").expect("the handler tag");
        let expected = vec![
            Attribute {
                name: "priority".to_string(),
                value: "10".to_string(),
            },
            Attribute {
                name: "from_transport".to_string(),
                value: "async".to_string(),
            },
        ];
        assert_eq!(tag.data, expected);
        assert!(service_map.services_by_tag("container.excluded").is_empty());
    }

    #[test]
    fn service() {
        let service_map = load_service_map("service");
        let alias = service_map.service("some_service").expect("the some_service alias");
        assert_eq!(alias.class, "stdClass");
        assert_eq!(alias.alias, "stdClass");
        assert!(service_map.service("missing_alias").is_none());
    }

    #[test]
    fn services() {
        let service_map = load_service_map("services");
        let ids: Vec<&str> = service_map
            .services()
            .iter()
            .map(|service| service.id.as_str())
            .collect();
        assert_eq!(
            ids,
            ["stdClass", "hidden", "image_type", "App\\Handler", "some_service"]
        );
    }

    #[test]
    fn empty_service_map() {
        let service_map = ServiceMap::default();
        assert!(service_map.service_class("stdClass").is_none());
        assert!(service_map.service("stdClass").is_none());
        assert!(service_map.services().is_empty());
        assert!(service_map.services_by_tag("form.type").is_empty());
    }

    #[test]
    fn rejects_malformed_xml() {
        assert!(ServiceMap::parse("<container><services></container>").is_err());
        assert!(ServiceMap::parse("<container a=\"&bogus;\"></container>").is_err());
    }
}

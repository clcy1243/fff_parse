//! Apple plist XML 简易解析器
//!
//! 使用最小化方式解析 FlexColor 生成的 plist，因为这些文件结构可预测。

use super::model::{ImageSetting, DateTime, ImageCorrection};

/// XML 节点，表示元素或文本
#[derive(Debug, Clone)]
pub(super) enum XmlNode {
    /// XML 元素节点，包含标签名和子节点
    Element {
        name: String,
        children: Vec<XmlNode>,
    },
    /// 纯文本节点
    Text(String),
}

/// 解析 plist XML 字符串，返回顶层节点列表
pub(super) fn parse_plist_nodes(xml: &str) -> Option<Vec<XmlNode>> {
    // Strip XML declaration and DOCTYPE
    let body = xml
        .find("<plist")
        .map(|i| &xml[i..])
        .unwrap_or(xml);

    let (nodes, _) = parse_xml_fragment(body);
    Some(nodes)
}

/// 递归 XML 解析器，返回 (节点列表, 已消费字节数)。
/// 遇到闭合标签 `</...>` 时停止，交由父级处理。
fn parse_xml_fragment(s: &str) -> (Vec<XmlNode>, usize) {
    let mut nodes = Vec::new();
    let mut pos = 0;
    let bytes = s.as_bytes();

    while pos < bytes.len() {
        if bytes[pos] == b'<' {
            // Closing tag — stop here; let the parent handle it
            if pos + 1 < bytes.len() && bytes[pos + 1] == b'/' {
                break;
            }
            // Comment / processing instruction / DOCTYPE — skip
            if pos + 1 < bytes.len() && (bytes[pos + 1] == b'?' || bytes[pos + 1] == b'!') {
                if let Some(end) = s[pos..].find('>') {
                    pos += end + 1;
                    continue;
                }
                break;
            }

            // Parse opening tag
            let tag_end = match s[pos..].find('>') {
                Some(e) => pos + e,
                None => break,
            };

            let tag_content = &s[pos + 1..tag_end];

            // Self-closing tag like <true/> or <false/>
            if tag_content.ends_with('/') {
                let name = tag_content.trim_end_matches('/').trim().to_string();
                nodes.push(XmlNode::Element {
                    name,
                    children: vec![],
                });
                pos = tag_end + 1;
                continue;
            }

            let name = tag_content
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_string();

            // Content starts right after the opening tag '>'
            let content_start = tag_end + 1;
            let (children, consumed) = parse_xml_fragment(&s[content_start..]);
            let content_end = content_start + consumed;

            // Expect the matching closing tag at content_end
            let close_tag = format!("</{}>", name);
            if s[content_end..].starts_with(&close_tag) {
                let inner = &s[content_start..content_end];
                let final_children = if children.is_empty() && !inner.contains('<') {
                    let text = inner.trim();
                    if text.is_empty() {
                        vec![]
                    } else {
                        vec![XmlNode::Text(decode_xml_entities(text))]
                    }
                } else {
                    children
                };

                nodes.push(XmlNode::Element {
                    name,
                    children: final_children,
                });

                pos = content_end + close_tag.len();
            } else {
                // Malformed XML — save what we have and stop
                nodes.push(XmlNode::Element {
                    name,
                    children,
                });
                pos = content_end;
            }
        } else {
            pos += 1;
        }
    }

    (nodes, pos)
}

/// 解码 XML 转义字符（如 `&amp;` → `&`）
fn decode_xml_entities(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

/// 在节点列表中递归查找指定名称的子元素
pub(super) fn find_child_element<'a>(nodes: &'a [XmlNode], name: &str) -> Option<&'a XmlNode> {
    for node in nodes {
        match node {
            XmlNode::Element {
                name: n,
                children,
            } => {
                if n == name {
                    return Some(node);
                }
                // Search children too
                if let Some(found) = find_child_element(children, name) {
                    return Some(found);
                }
            }
            _ => {}
        }
    }
    None
}

/// 获取元素节点的所有子节点引用
pub(super) fn element_children(node: &XmlNode) -> Vec<&XmlNode> {
    match node {
        XmlNode::Element { children, .. } => children.iter().collect(),
        _ => vec![],
    }
}

/// 获取元素节点的文本内容，`<true/>`/`<false/>` 返回标签名本身
pub(super) fn get_element_text(node: &XmlNode) -> Option<String> {
    match node {
        XmlNode::Element { name, children } => {
            // For <true/> and <false/>, the tag name IS the value
            if name == "true" || name == "false" {
                return Some(name.clone());
            }
            // Get text from children
            for child in children {
                if let XmlNode::Text(t) = child {
                    return Some(t.clone());
                }
            }
            // Empty element
            Some(String::new())
        }
        XmlNode::Text(t) => Some(t.clone()),
    }
}

/// 获取元素节点的标签名
fn get_element_name(node: &XmlNode) -> Option<&str> {
    match node {
        XmlNode::Element { name, .. } => Some(name),
        _ => None,
    }
}

/// 从配置文件 dict 节点（InputProfile/RGBProfile）中提取 "Name" 字符串。
/// 格式为：`<dict><key>Name</key><string>...</string>...</dict>`
fn get_profile_name_from_dict(dict_node: &XmlNode) -> Option<String> {
    if get_element_name(dict_node) != Some("dict") {
        return None;
    }
    let children = element_children(dict_node);
    let mut i = 0;
    while i + 1 < children.len() {
        if get_element_text(children[i]).as_deref() == Some("Name") {
            return get_element_text(children[i + 1]);
        }
        i += 2;
    }
    None
}

/// 解析图像设置数组节点，返回所有设置条目
pub(super) fn parse_image_settings_array(array_node: &XmlNode) -> Option<Vec<ImageSetting>> {
    let children = element_children(array_node);
    let mut settings = Vec::new();

    for child in children {
        if get_element_name(child) == Some("dict") {
            if let Some(setting) = parse_single_setting(child) {
                settings.push(setting);
            }
        }
    }

    Some(settings)
}

/// 解析单条图像设置的 dict 节点
fn parse_single_setting(dict_node: &XmlNode) -> Option<ImageSetting> {
    let children = element_children(dict_node);
    let mut name = String::new();
    let mut info = String::new();
    let mut flags = 0i64;
    let mut created = DateTime::default();
    let mut modified = DateTime::default();
    let mut correction = ImageCorrection::default();
    let mut geometry = super::model::ScanGeometry::default();

    let mut i = 0;
    while i + 1 < children.len() {
        let key = get_element_text(children[i]).unwrap_or_default();
        let val = children[i + 1];

        match key.as_str() {
            "Name" => name = get_element_text(val).unwrap_or_default(),
            "Info" => info = get_element_text(val).unwrap_or_default(),
            "Flags" => flags = get_element_text(val).and_then(|s| s.parse().ok()).unwrap_or(0),
            "Created" => created = parse_datetime_dict(val),
            "Modified" => modified = parse_datetime_dict(val),
            "ImageCorrection" => correction = parse_image_correction(val),
            "ImageDescription" => {
                for pair in element_children(val).chunks_exact(2) {
                    let name = get_element_text(pair[0]).unwrap_or_default();
                    let v = get_element_text(pair[1]).unwrap_or_default();
                    let number = v.parse::<f64>().unwrap_or(0.);
                    if !number.is_finite() {
                        continue;
                    }
                    match name.as_str() {
                        "CropLeft" => geometry.crop_cm[0] = number,
                        "CropTop" => geometry.crop_cm[1] = number,
                        "CropRight" => geometry.crop_cm[2] = number,
                        "CropBottom" => geometry.crop_cm[3] = number,
                        "Zoom" => geometry.zoom = number,
                        "Resolution" => geometry.resolution = number,
                        "Rotation" => geometry.rotation = number as i64,
                        "Mirror" => {
                            geometry.mirror =
                                get_element_name(pair[1]) == Some("true") || v == "true"
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }

        i += 2;
    }

    correction.geometry = geometry;
    Some(ImageSetting {
        name,
        info,
        flags,
        created,
        modified,
        correction,
    })
}

/// 解析日期时间 dict 节点
fn parse_datetime_dict(dict_node: &XmlNode) -> DateTime {
    let children = element_children(dict_node);
    let mut dt = DateTime::default();

    let mut i = 0;
    while i + 1 < children.len() {
        let key = get_element_text(children[i]).unwrap_or_default();
        let val: i32 = get_element_text(children[i + 1])
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);

        match key.as_str() {
            "Year" => dt.year = val,
            "Month" => dt.month = val,
            "Day" => dt.day = val,
            "Hour" => dt.hour = val,
            "Minute" => dt.minute = val,
            "Second" => dt.second = val,
            _ => {}
        }

        i += 2;
    }

    dt
}

/// 解析图像校正参数 dict 节点
fn parse_image_correction(dict_node: &XmlNode) -> ImageCorrection {
    let children = element_children(dict_node);
    let mut corr = ImageCorrection::default();
    corr.gamma = 2.0; // default
    corr.ev = 1.0; // default: no exposure compensation (1.0 = unity multiplier)

    let mut i = 0;
    while i + 1 < children.len() {
        let key = get_element_text(children[i]).unwrap_or_default();
        let val = children[i + 1];
        let val_text = get_element_text(val).unwrap_or_default();
        let val_name = get_element_name(val).unwrap_or("");

        let int_val = || val_text.parse::<i64>().unwrap_or(0);
        let float_val = || val_text.parse::<f64>().unwrap_or(0.0);
        let bool_val = || val_name == "true" || val_text == "true";

        // Store raw param for display
        let display_val = match val_name {
            "true" => "true".to_string(),
            "false" => "false".to_string(),
            "array" | "dict" => "[complex]".to_string(),
            _ => val_text.clone(),
        };
        if key != "streamableVersion" && key != "Gradations" {
            corr.raw_params.push((key.clone(), display_val));
        }

        match key.as_str() {
            "Contrast" => corr.contrast = int_val(),
            "Brightness" => corr.brightness = int_val(),
            "Gamma" => corr.gamma = float_val(),
            "Lightness" => corr.lightness = int_val(),
            "Saturation" => corr.saturation = int_val(),
            "ColorTemperature" => corr.color_temperature = int_val(),
            "Tint" => corr.tint = int_val(),
            "EV" => corr.ev = float_val(),
            "FilmCurve" => corr.film_curve = int_val(),
            "FilmType" => corr.film_type = int_val(),
            "ColorModel" => corr.color_model = int_val(),
            "ApplySliders" => corr.apply_sliders = bool_val(),
            "ApplyCurves" => corr.apply_curves = bool_val(),
            "ApplyHistogram" => corr.apply_histogram = bool_val(),
            "ApplyUSM" => corr.apply_usm = bool_val(),
            "ApplyDust" => corr.apply_dust = bool_val(),
            "ApplyCC" => corr.apply_cc = bool_val(),
            "ApplyCNFilter" => corr.apply_cn_filter = bool_val(),
            "USMAmount" => corr.usm_amount = int_val(),
            "USMRadius" => corr.usm_radius = int_val(),
            "USMDarkLimit" => corr.usm_dark_limit = int_val(),
            "USMNoiseLimit" => corr.usm_noise_limit = int_val(),
            "USMColFactor" => corr.usm_col_factor = parse_int_array(val),
            "Threshold" => corr.threshold = int_val(),
            "DustLevel" => corr.dust_level = int_val(),
            "ColorNoiseRadius" => corr.color_noise_radius = int_val(),
            "NoiseFilterBias" => corr.noise_filter_bias = int_val(),
            "LensCorrection" => corr.lens_correction = int_val(),
            "VignetteAmount" => corr.vignette_amount = int_val(),
            "EnhancedShadow" => corr.enhanced_shadow = bool_val(),
            "RemoveCastHighlight" => corr.remove_cast_highlight = bool_val(),
            "RemoveCastShadow" => corr.remove_cast_shadow = bool_val(),
            "EmbedProfile" => corr.embed_profile = bool_val(),
            "Convert" => corr.convert = bool_val(),
            "SoftProof" => corr.soft_proof = bool_val(),
            "AutoHighlight" => corr.auto_highlight = int_val(),
            "AutoShadow" => corr.auto_shadow = int_val(),
            "Mode" => corr.mode = int_val(),
            "Gradations" => {
                corr.gradations = parse_gradations(val);
            }
            "Shadow" => {
                corr.shadow = parse_int_array_4(val);
            }
            "Gray" => {
                corr.gray = parse_int_array_4(val);
            }
            "Highlight" => {
                corr.highlight = parse_int_array_4(val);
            }
            "ColorCorr" => {
                corr.color_corr = parse_int_array(val);
            }
            "GradationSliders" => {
                let arr = parse_int_array(val);
                if arr.len() >= 3 {
                    corr.gradation_sliders = [arr[0], arr[1], arr[2]];
                }
            }
            "InputProfile" => {
                // InputProfile is a dict with a "Name" key
                if let Some(name) = get_profile_name_from_dict(val) {
                    corr.input_profile_name = Some(name);
                }
            }
            "RGBProfile" => {
                if let Some(name) = get_profile_name_from_dict(val) {
                    corr.rgb_profile_name = Some(name);
                }
            }
            "GrayProfile" => corr.gray_profile_name = get_profile_name_from_dict(val),
            "CMYKProfile" => corr.cmyk_profile_name = get_profile_name_from_dict(val),
            "EndPoints" => corr.end_points = parse_int_array(val),
            "DotColor" => {
                corr.dot_color = parse_int_array(val);
            }
            _ => {}
        }

        i += 2;
    }

    corr
}

/// 解析各通道色调曲线数据
fn parse_gradations(array_node: &XmlNode) -> Vec<Vec<(i64, i64, i64)>> {
    let mut channels = Vec::new();
    for channel_dict in element_children(array_node) {
        if get_element_name(channel_dict) != Some("dict") {
            continue;
        }
        let dict_children = element_children(channel_dict);
        let mut i = 0;
        while i + 1 < dict_children.len() {
            let key = get_element_text(dict_children[i]).unwrap_or_default();
            if key == "Points" {
                let points = parse_gradation_points(dict_children[i + 1]);
                channels.push(points);
            }
            i += 2;
        }
    }
    channels
}

/// 解析单通道色调曲线的控制点列表
fn parse_gradation_points(array_node: &XmlNode) -> Vec<(i64, i64, i64)> {
    let mut points = Vec::new();
    for point_dict in element_children(array_node) {
        if get_element_name(point_dict) != Some("dict") {
            continue;
        }
        let children = element_children(point_dict);
        let mut x = 0i64;
        let mut y = 0i64;
        let mut dy = 1i64;
        let mut i = 0;
        while i + 1 < children.len() {
            let key = get_element_text(children[i]).unwrap_or_default();
            let val: i64 = get_element_text(children[i + 1])
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            match key.as_str() {
                "X" => x = val,
                "Y" => y = val,
                "DY" => dy = val,
                _ => {}
            }
            i += 2;
        }
        points.push((x, y, dy));
    }
    points
}

/// 将 `<array>` 中的 `<integer>` 元素解析为 `Vec<i64>`
fn parse_int_array(array_node: &XmlNode) -> Vec<i64> {
    element_children(array_node)
        .iter()
        .filter_map(|n| get_element_text(n).and_then(|s| s.parse::<i64>().ok()))
        .collect()
}

/// 将 `<array>` 中的 4 个整数解析为 `[i64; 4]`（用于暗部/中间调/高光色阶）
fn parse_int_array_4(array_node: &XmlNode) -> [i64; 4] {
    let vals = parse_int_array(array_node);
    [
        vals.first().copied().unwrap_or(0),
        vals.get(1).copied().unwrap_or(0),
        vals.get(2).copied().unwrap_or(0),
        vals.get(3).copied().unwrap_or(0),
    ]
}

/// 解析 FlexColor 设置 XML 预设文件，提取图像校正参数。
/// 文件格式与嵌入的编辑历史相同，结构为：dict > ImageSetting > dict > ImageCorrection > dict
pub fn parse_settings_xml(xml_str: &str) -> Option<ImageCorrection> {
    let nodes = parse_plist_nodes(xml_str)?;
    let root_dict = find_child_element(&nodes, "dict")?;
    let root_children = element_children(root_dict);

    let mut i = 0;
    while i + 1 < root_children.len() {
        let key = get_element_text(root_children[i]).unwrap_or_default();
        let val = root_children[i + 1];

        if key == "ImageSetting" {
            // ImageSetting is a dict containing ImageCorrection
            let setting_children = element_children(val);
            let mut j = 0;
            while j + 1 < setting_children.len() {
                let skey = get_element_text(setting_children[j]).unwrap_or_default();
                if skey == "ImageCorrection" {
                    return Some(parse_image_correction(setting_children[j + 1]));
                }
                j += 2;
            }
        }
        i += 2;
    }

    None
}

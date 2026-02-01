//! Unit tests for Fever API parameter parsing

use std::collections::HashMap;

// Test that mark operations properly parse the `before` parameter
#[test]
fn test_mark_feed_before_param_parsing() {
    // Simulate body params from a Fever client
    let body = "api_key=test123&mark=feed&as=read&id=1&before=1738430000";
    let body_params: HashMap<String, String> = serde_urlencoded::from_str(body).unwrap();
    
    assert_eq!(body_params.get("mark"), Some(&"feed".to_string()));
    assert_eq!(body_params.get("as"), Some(&"read".to_string()));
    assert_eq!(body_params.get("id"), Some(&"1".to_string()));
    assert_eq!(body_params.get("before"), Some(&"1738430000".to_string()));
}

#[test]
fn test_mark_group_before_param_parsing() {
    let body = "api_key=test123&mark=group&as=read&id=2&before=1738430000";
    let body_params: HashMap<String, String> = serde_urlencoded::from_str(body).unwrap();
    
    assert_eq!(body_params.get("mark"), Some(&"group".to_string()));
    assert_eq!(body_params.get("as"), Some(&"read".to_string()));
    assert_eq!(body_params.get("id"), Some(&"2".to_string()));
    assert_eq!(body_params.get("before"), Some(&"1738430000".to_string()));
}

#[test]
fn test_mark_item_parsing() {
    let body = "api_key=test123&mark=item&as=read&id=42";
    let body_params: HashMap<String, String> = serde_urlencoded::from_str(body).unwrap();
    
    assert_eq!(body_params.get("mark"), Some(&"item".to_string()));
    assert_eq!(body_params.get("as"), Some(&"read".to_string()));
    assert_eq!(body_params.get("id"), Some(&"42".to_string()));
    assert!(body_params.get("before").is_none());
}

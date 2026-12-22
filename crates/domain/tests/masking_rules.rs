//! Which columns are masked and how.

use query_pass_domain::{
    masking::{ColumnRef, Exception, Kind, Pattern, RuleError, Rules},
    schema::{Column, Holds},
    statement::ReadStatement,
};

fn column(table: &str, column: &str) -> ColumnRef {
    ColumnRef {
        database: "app_db".to_owned(),
        table: table.to_owned(),
        column: column.to_owned(),
        holds: Holds::Anything,
    }
}

fn matches(pattern: &str, name: &str) -> bool {
    pattern
        .parse::<Pattern>()
        .is_ok_and(|pattern| pattern.matches(name))
}

#[test]
fn the_defaults_cover_usual_names() {
    let rules = Rules::default();
    for (kind, names) in [
        (
            Kind::Email,
            "email Billing_Email userEmail emails email_address2 email_verified_at",
        ),
        (
            Kind::Phone,
            "phone home_phone phoneNumber mobile mobileNo phone_id",
        ),
        (
            Kind::Name,
            "name login nickname nick_name surname first_name lastName billing_first_name \
             middleName full_name username userName user_name customer_name clientName \
             contact_person_name cardHolderName",
        ),
        (
            Kind::Address,
            "address shipping_address ip_address addressLine1 address_id street postcode \
             birth_date dateOfBirth birthday",
        ),
        (
            Kind::Secret,
            "PASSWORD_HASH password userPassword passwd api_token accessToken token_id secret \
             client_secret file_hash passport_no iban customerIban api_key apiKey apikey \
             card_number creditCardNumber",
        ),
    ] {
        for name in names.split_whitespace() {
            let found = rules.kind_of(&column("users", name));
            // `email_address2` is an address as well, and the strictest kind wins.
            let expected = if name == "email_address2" {
                Kind::Address
            } else {
                kind
            };
            assert_eq!(found, Some(expected), "{name}");
        }
    }
}

#[test]
fn the_defaults_leave_ordinary_columns_alone() {
    let rules = Rules::default();
    for name in "id product_id hostname filename created_at status total price currency country \
                 table_name brand_name description quantity user_id card_type"
        .split_whitespace()
    {
        assert_eq!(rules.kind_of(&column("orders", name)), None, "{name}");
    }
}

#[test]
fn a_star_stands_for_any_text() {
    assert!(matches("*_email", "work_email"));
    assert!(matches("*_email", "_email"));
    assert!(!matches("*_email", "email"));
    assert!(!matches("*_email", "work_email_id"));
    assert!(matches("contact*", "contact"));
    assert!(matches("*mail*", "e_mail_2"));
    assert!(matches("a*b*c", "a_b_b_c"));
    assert!(!matches("a*b*c", "a_c"));
    assert!(!matches("ab*ba", "aba"));
    assert!(matches("*", "anything"));
}

#[test]
fn invalid_patterns_and_exceptions_are_refused() {
    for text in ["", "a b", "a.b", "a;b"] {
        assert_eq!(text.parse::<Pattern>(), Err(RuleError::Pattern), "{text}");
    }
    for text in ["", "name", "a..b", "a.b.c.d", ".name"] {
        assert_eq!(
            text.parse::<Exception>(),
            Err(RuleError::Exception),
            "{text}"
        );
    }
}

#[test]
fn the_strictest_rule_wins() {
    let mut rules = Rules::default();
    let own = r#"{"pattern": "email", "kind": "secret"}"#;
    rules.rules.push(serde_json::from_str(own).unwrap());

    assert_eq!(rules.kind_of(&column("users", "email")), Some(Kind::Secret));
}

fn with_exception(exception: &str) -> Rules {
    Rules {
        exceptions: exception.parse().into_iter().collect(),
        ..Rules::default()
    }
}

#[test]
fn an_exception_shows_a_single_column() {
    let rules = with_exception("products.name");
    assert_eq!(rules.kind_of(&column("products", "name")), None);
    assert_eq!(
        rules.kind_of(&column("products", "email")),
        Some(Kind::Email)
    );
    assert_eq!(rules.kind_of(&column("users", "name")), Some(Kind::Name));

    let rules = with_exception("other_db.products.name");
    assert_eq!(rules.kind_of(&column("products", "name")), Some(Kind::Name));
}

#[test]
fn rules_survive_saving() {
    let rules = with_exception("app_db.products.name");
    assert_eq!(rules.exceptions.len(), 1);

    let saved = serde_json::to_string(&rules).unwrap();

    assert_eq!(serde_json::from_str::<Rules>(&saved).unwrap(), rules);
    assert!(serde_json::from_str::<Exception>("\"name\"").is_err());
}

#[test]
fn masking_does_not_change_what_may_run() {
    assert!(ReadStatement::parse("SELECT email, password FROM users").is_ok());
}

/// Tables of well-known applications with the types of their columns. `!` stands in front of a
/// column that holds nothing personal and has to stay readable.
const KNOWN_TABLES: &[(&str, &str)] = &[
    (
        "wordpress wp_users",
        "!ID:bigint(20) user_login:varchar(60) user_pass:varchar(255) user_nicename:varchar(50) \
         user_email:varchar(100) user_activation_key:varchar(255) !user_status:int(11) \
         !user_registered:datetime display_name:varchar(250)",
    ),
    (
        "wordpress wp_comments",
        "!comment_ID:bigint comment_author:tinytext comment_author_email:varchar(100) \
         comment_author_url:varchar(200) comment_author_IP:varchar(100) !comment_date:datetime \
         !comment_approved:varchar(20) !comment_type:varchar(20) !user_id:bigint",
    ),
    (
        "magento customer_entity",
        "!entity_id:int !website_id:smallint email:varchar(255) !group_id:smallint \
         !store_id:smallint !created_at:timestamp !is_active:smallint firstname:varchar(255) \
         middlename:varchar(255) lastname:varchar(255) dob:date password_hash:varchar(128) \
         rp_token:varchar(128) !rp_token_created_at:datetime taxvat:varchar(50) \
         !gender:smallint !failures_num:smallint",
    ),
    (
        "magento sales_order",
        "!entity_id:int !state:varchar(32) !status:varchar(32) !grand_total:decimal(20,4) \
         !tax_amount:decimal(20,4) !base_tax_amount:decimal(20,4) !shipping_tax_amount:decimal(20,4) \
         !customer_id:int !customer_is_guest:smallint !email_sent:tinyint(1) customer_dob:datetime \
         customer_email:varchar(128) customer_firstname:varchar(128) customer_lastname:varchar(128) \
         customer_taxvat:varchar(32) remote_ip:varchar(45) !total_item_count:smallint \
         !order_currency_code:varchar(3)",
    ),
    (
        "magento sales_order_address",
        "!region:varchar(255) postcode:varchar(255) lastname:varchar(255) street:varchar(255) \
         !city:varchar(255) email:varchar(255) telephone:varchar(255) !country_id:varchar(2) \
         firstname:varchar(255) fax:varchar(255) !company:varchar(255) vat_id:text",
    ),
    (
        "drupal users_field_data",
        "!uid:int !langcode:varchar(12) name:varchar(60) pass:varchar(255) mail:varchar(254) \
         !timezone:varchar(32) !status:tinyint !created:int !access:int init_mail:varchar(254)",
    ),
    (
        "prestashop ps_customer",
        "!id_customer:int !id_gender:int secure_key:varchar(32) email:varchar(255) \
         passwd:varchar(255) !last_passwd_gen:timestamp birthday:date firstname:varchar(255) \
         lastname:varchar(255) !newsletter:tinyint(1) ip_registration_newsletter:varchar(15) \
         !active:tinyint(1) reset_password_token:varchar(40) !date_add:datetime",
    ),
    (
        "prestashop ps_address",
        "!id_address:int !alias:varchar(32) !company:varchar(255) lastname:varchar(255) \
         firstname:varchar(255) address1:varchar(128) address2:varchar(128) postcode:varchar(12) \
         !city:varchar(64) phone:varchar(32) phone_mobile:varchar(32) vat_number:varchar(32) \
         dni:varchar(16)",
    ),
    (
        "laravel users",
        "!id:bigint name:varchar(255) email:varchar(255) !email_verified_at:timestamp \
         password:varchar(255) two_factor_secret:text two_factor_recovery_codes:text \
         remember_token:varchar(100) !created_at:timestamp !updated_at:timestamp",
    ),
    (
        "laravel sessions",
        "!user_id:bigint ip_address:varchar(45) !last_activity:int",
    ),
    (
        "django auth_user",
        "!id:int password:varchar(128) !last_login:datetime(6) !is_superuser:tinyint(1) \
         username:varchar(150) first_name:varchar(150) last_name:varchar(150) email:varchar(254) \
         !is_staff:tinyint(1) !is_active:tinyint(1) !date_joined:datetime(6)",
    ),
    (
        "django django_session",
        "session_key:varchar(40) !expire_date:datetime(6)",
    ),
    (
        "an employees table",
        "!id:int ssn:char(11) tel:varchar(20) fax:varchar(20) dob:date pin:char(4) cvv:char(3) \
         otp_code:char(6) bank_account:varchar(34) private_key:text given_name:varchar(50) \
         family_name:varchar(50) recipient:varchar(100) contact_person:varchar(100) zip:varchar(10) \
         street_name:varchar(100) ip:varchar(45) last_ip:varchar(45) pwd:varchar(100) \
         author_name:varchar(100) !manager_id:int !shipping_address_id:int !token_id:bigint !phone_count:int \
         !is_mobile:tinyint(1) !salary_grade:varchar(5) !password_changed_at:datetime \
         birth_registered_at:datetime !department:varchar(50) !vat_rate:decimal(5,2)",
    ),
];

#[test]
fn the_defaults_cover_well_known_applications() {
    let rules = Rules::default();
    for (table, columns) in KNOWN_TABLES {
        for text in columns.split_whitespace() {
            let (name, data_type) = text.split_once(':').unwrap();
            let (is_harmless, name) = match name.strip_prefix('!') {
                Some(name) => (true, name),
                None => (false, name),
            };
            let of_type = Column {
                data_type: data_type.to_owned(),
                ..Column::default()
            };
            let known = ColumnRef {
                holds: of_type.holds(),
                ..column(table, name)
            };
            let kind = rules.kind_of(&known);
            assert_eq!(kind.is_none(), is_harmless, "{table}.{name}: {kind:?}");
        }
    }
}

#[test]
fn a_type_never_overrules_an_exact_rule_or_a_date_of_birth() {
    let mut rules = Rules::default();
    let holding = |name: &str, holds| ColumnRef {
        holds,
        ..column("users", name)
    };
    assert_eq!(rules.kind_of(&holding("email_ok", Holds::Flag)), None);
    let own = r#"{"pattern": "email_ok", "kind": "email"}"#;
    rules.rules.push(serde_json::from_str(own).unwrap());

    let kind = |name, holds| rules.kind_of(&holding(name, holds));
    assert_eq!(kind("email_ok", Holds::Flag), Some(Kind::Email));
    assert_eq!(kind("birth_at", Holds::Moment), Some(Kind::Address));
    assert_eq!(kind("phone", Holds::WholeNumber), Some(Kind::Phone));
    assert_eq!(kind("card_number", Holds::WholeNumber), Some(Kind::Secret));
    assert_eq!(kind("password_id", Holds::Anything), Some(Kind::Secret));
}

/// The user has seen the column, so the type corrects only the rules that came with the app.
#[test]
fn a_type_never_overrules_a_rule_of_the_user() {
    let mut rules = Rules::default();
    let holding = |name: &str, holds| ColumnRef {
        holds,
        ..column("users", name)
    };
    let own = [
        ("*salary*", "secret", "gross_salary", Holds::Fraction),
        ("diagnos*", "secret", "diagnosed_on", Holds::Moment),
        ("*hiv*", "secret", "is_hiv_positive", Holds::Flag),
        ("*passport*", "secret", "passport_id", Holds::WholeNumber),
        ("*residence*", "address", "residence_id", Holds::WholeNumber),
        ("*shelter*", "address", "in_shelter", Holds::Flag),
    ];
    for (_, _, name, holds) in own {
        assert_eq!(rules.kind_of(&holding(name, holds)), None, "{name}");
    }
    for (pattern, kind, ..) in own {
        let rule = serde_json::json!({"pattern": pattern, "kind": kind});
        rules.rules.push(serde_json::from_value(rule).unwrap());
    }
    for (_, _, name, holds) in own {
        assert!(rules.kind_of(&holding(name, holds)).is_some(), "{name}");
    }
    assert_eq!(rules.kind_of(&holding("email_ok", Holds::Flag)), None);
}

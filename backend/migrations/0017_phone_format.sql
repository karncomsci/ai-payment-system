-- New address submissions must store a canonical Thai mobile number: 10 digits
-- starting with 06, 08 or 09. NOT VALID avoids failing the migration on any
-- legacy rows while still enforcing the rule for every new or updated row.
ALTER TABLE addresses
    ADD CONSTRAINT addresses_phone_thai_mobile
    CHECK (phone ~ '^0[689][0-9]{8}$') NOT VALID;

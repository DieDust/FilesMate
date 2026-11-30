CREATE TRIGGER posting_inserted AFTER INSERT ON postings BEGIN
    INSERT INTO gram_counts VALUES (NEW.gram, 1)
    ON CONFLICT (gram) DO UPDATE SET hits = hits + 1;
END;

CREATE TRIGGER posting_deleted AFTER DELETE ON postings BEGIN
    UPDATE gram_counts SET hits = hits - 1 WHERE gram = OLD.gram;
    DELETE FROM gram_counts WHERE gram = OLD.gram AND hits = 0;
END;

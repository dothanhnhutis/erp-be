ALTER TABLE purchase_order_lines
    DROP CONSTRAINT uq_purchase_order_lines_po_id_line_no;

ALTER TABLE purchase_order_lines
    ADD CONSTRAINT uq_purchase_order_lines_po_id_line_no UNIQUE (po_id, line_no)
        DEFERRABLE INITIALLY IMMEDIATE;

ALTER TABLE goods_receipt_lines
    DROP CONSTRAINT uq_goods_receipt_lines_gr_id_line_no;

ALTER TABLE goods_receipt_lines
    ADD CONSTRAINT uq_goods_receipt_lines_gr_id_line_no UNIQUE (gr_id, line_no)
        DEFERRABLE INITIALLY IMMEDIATE;

ALTER TABLE stock_opening_lines
    DROP CONSTRAINT uq_stock_opening_lines_opening_id_line_no;

ALTER TABLE stock_opening_lines
    ADD CONSTRAINT uq_stock_opening_lines_opening_id_line_no UNIQUE (opening_id, line_no)
        DEFERRABLE INITIALLY IMMEDIATE;

ALTER TABLE stock_transfer_lines
    DROP CONSTRAINT uq_stock_transfer_lines_transfer_id_line_no;

ALTER TABLE stock_transfer_lines
    ADD CONSTRAINT uq_stock_transfer_lines_transfer_id_line_no UNIQUE (transfer_id, line_no)
        DEFERRABLE INITIALLY IMMEDIATE;

ALTER TABLE stock_issue_lines
    DROP CONSTRAINT uq_stock_issue_lines_issue_id_line_no;

ALTER TABLE stock_issue_lines
    ADD CONSTRAINT uq_stock_issue_lines_issue_id_line_no UNIQUE (issue_id, line_no)
        DEFERRABLE INITIALLY IMMEDIATE;

ALTER TABLE stock_adjustment_lines
    DROP CONSTRAINT uq_stock_adjustment_lines_adjustment_id_line_no;

ALTER TABLE stock_adjustment_lines
    ADD CONSTRAINT uq_stock_adjustment_lines_adjustment_id_line_no UNIQUE (adjustment_id, line_no)
        DEFERRABLE INITIALLY IMMEDIATE;

ALTER TABLE sales_order_lines
    DROP CONSTRAINT uq_sales_order_lines_so_id_line_no;

ALTER TABLE sales_order_lines
    ADD CONSTRAINT uq_sales_order_lines_so_id_line_no UNIQUE (so_id, line_no)
        DEFERRABLE INITIALLY IMMEDIATE;

ALTER TABLE customer_return_lines
    DROP CONSTRAINT uq_customer_return_lines_return_id_line_no;

ALTER TABLE customer_return_lines
    ADD CONSTRAINT uq_customer_return_lines_return_id_line_no UNIQUE (return_id, line_no)
        DEFERRABLE INITIALLY IMMEDIATE;

ALTER TABLE customer_invoice_lines
    DROP CONSTRAINT uq_customer_invoice_lines_invoice_id_line_no;

ALTER TABLE customer_invoice_lines
    ADD CONSTRAINT uq_customer_invoice_lines_invoice_id_line_no UNIQUE (invoice_id, line_no)
        DEFERRABLE INITIALLY IMMEDIATE;

ALTER TABLE vendor_invoice_lines
    DROP CONSTRAINT uq_vendor_invoice_lines_invoice_id_line_no;

ALTER TABLE vendor_invoice_lines
    ADD CONSTRAINT uq_vendor_invoice_lines_invoice_id_line_no UNIQUE (invoice_id, line_no)
        DEFERRABLE INITIALLY IMMEDIATE;

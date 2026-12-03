# Makes the two encrypted sample PDFs (fictional text) used by the tests:
#   encrypted-owner-only.pdf     AES-256 (V5 R6), owner password only: opens with no password
#   encrypted-user-password.pdf  AES-256 (V5 R6), needs a password to open
# Requires reportlab and PyMuPDF.  python3 make_encrypted_samples.py
import fitz
from reportlab.pdfgen import canvas
from reportlab.lib.pagesizes import letter

def plain(path):
    c = canvas.Canvas(path, pagesize=letter, invariant=1)
    c.setTitle("Parenting plan")
    for lines in (["Page one: pickup schedule for Alex Example", "Exchange on March 3, 2025 at 5 PM"],
                  ["Page two: holiday notes", "Second weekend agreed"],
                  ["Page three: signed 2025-03-10"]):
        y = 720
        for l in lines:
            c.drawString(72, y, l); y -= 20
        c.showPage()
    c.save()
    doc = fitz.open(path)
    md = doc.metadata
    md["creationDate"] = "D:20250303091500-05'00'"
    doc.set_metadata(md)
    return doc

plain("/tmp/plain.pdf").save("encrypted-owner-only.pdf", encryption=fitz.PDF_ENCRYPT_AES_256,
                              owner_pw="owner-example", user_pw="")
plain("/tmp/plain.pdf").save("encrypted-user-password.pdf", encryption=fitz.PDF_ENCRYPT_AES_256,
                              owner_pw="owner-example", user_pw="user-example")
